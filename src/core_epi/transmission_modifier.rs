//! Builder for infectiousness and susceptibility modifiers and policies,
//! installed with [`InfectionManager::set_modifier`]
//! and [`InfectionManager::set_policy`].

use std::fmt;
use std::ops::{
    Bound, Range, RangeBounds, RangeFrom, RangeFull, RangeInclusive, RangeTo, RangeToInclusive,
};
use std::rc::Rc;

use crate::calendar::{self, CalendarContext, Date, Day, FieldOptions, Week};
use crate::core_epi::infection_manager::InfectionManager;
use crate::core_epi::modifier_kinds::{ModifierGroup, ModifierGroupSpec};
use crate::core_epi::step_fn::StepFn;
use crate::entity::property::Property;
use crate::entity::{ContextEntitiesExt, Entity, EntityId};
use crate::{Context, ContextBase};

/// A factor that is a constant or a [`StepFn`] of the time elapsed since the
/// modifier took effect.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierValue(Value);

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Constant(f64),
    Steps(StepFn),
}

impl ModifierValue {
    fn max(&self) -> f64 {
        match &self.0 {
            Value::Constant(factor) => *factor,
            Value::Steps(steps) => steps.values().fold(f64::NEG_INFINITY, f64::max),
        }
    }

    fn assert_valid(&self, side: &str) {
        let check = |factor: f64| {
            assert!(
                factor.is_finite() && factor >= 0.0,
                "{side} modifier must be finite and non-negative, got {factor}"
            );
        };
        match &self.0 {
            Value::Constant(factor) => check(*factor),
            Value::Steps(steps) => steps.values().for_each(check),
        }
    }
}

impl From<f64> for ModifierValue {
    fn from(factor: f64) -> Self {
        Self(Value::Constant(factor))
    }
}

impl From<StepFn> for ModifierValue {
    fn from(steps: StepFn) -> Self {
        Self(Value::Steps(steps))
    }
}

type PersonFactorFn<E, A> = Rc<dyn Fn(&Context, EntityId<E>, f64, &A) -> f64>;

/// One side of a modifier: a constant, a step function, or a person closure.
pub(super) enum Factor<E: Entity, A> {
    Constant(f64),
    Steps { steps: StepFn, max: f64 },
    PersonFn { f: PersonFactorFn<E, A>, max: f64 },
}

impl<E: Entity, A> Clone for Factor<E, A> {
    fn clone(&self) -> Self {
        match self {
            Self::Constant(factor) => Self::Constant(*factor),
            Self::Steps { steps, max } => Self::Steps {
                steps: steps.clone(),
                max: *max,
            },
            Self::PersonFn { f, max } => Self::PersonFn {
                f: Rc::clone(f),
                max: *max,
            },
        }
    }
}

impl<E: Entity, A: 'static> Factor<E, A> {
    fn from_value(side: &str, value: ModifierValue) -> Self {
        value.assert_valid(side);
        let max = value.max();
        match value.0 {
            Value::Constant(factor) => Self::Constant(factor),
            Value::Steps(steps) => Self::Steps { steps, max },
        }
    }

    fn checked_person_fn(
        side: &'static str,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64, &A) -> f64 + 'static,
    ) -> Self {
        let checked = move |context: &Context, person: EntityId<E>, elapsed: f64, arg: &A| {
            let factor = f(context, person, elapsed, arg);
            assert!(
                factor.is_finite() && (0.0..=max).contains(&factor),
                "{side} modifier must return finite values in [0, {max}], got {factor}"
            );
            factor
        };
        Self::PersonFn {
            f: Rc::new(checked),
            max,
        }
    }
}

impl<E: Entity, A> Factor<E, A> {
    pub(super) fn max(&self) -> f64 {
        match self {
            Self::Constant(factor) => *factor,
            Self::Steps { max, .. } | Self::PersonFn { max, .. } => *max,
        }
    }

    /// Evaluate the factor at `elapsed` since it took effect.
    pub(super) fn eval(
        &self,
        context: &Context,
        person: EntityId<E>,
        elapsed: f64,
        arg: &A,
    ) -> f64 {
        match self {
            Self::Constant(factor) => *factor,
            Self::Steps { steps, .. } => steps.at(elapsed),
            Self::PersonFn { f, .. } => f(context, person, elapsed, arg),
        }
    }
}

type PersonPredicate<E> = Rc<dyn Fn(&Context, EntityId<E>) -> bool>;
type PlacePredicate<E, R> = Rc<dyn Fn(&Context, EntityId<E>, &R) -> bool>;

pub(super) enum Condition<E: Entity, R> {
    Person(PersonPredicate<E>),
    Place(PlacePredicate<E, R>),
}

impl<E: Entity, R> Clone for Condition<E, R> {
    fn clone(&self) -> Self {
        match self {
            Self::Person(f) => Self::Person(Rc::clone(f)),
            Self::Place(f) => Self::Place(Rc::clone(f)),
        }
    }
}

impl<E: Entity, R> Condition<E, R> {
    pub(super) fn matches(
        &self,
        context: &Context,
        person: EntityId<E>,
        place: Option<&R>,
    ) -> bool {
        match self {
            Self::Person(predicate) => predicate(context, person),
            Self::Place(predicate) => place.is_some_and(|p| predicate(context, person, p)),
        }
    }
}

mod sealed {
    use std::ops::Bound;

    use crate::calendar::Day;

    pub trait Sealed {
        fn into_day_bounds(self) -> (Bound<Day>, Bound<Day>);
    }
}

/// Validates a resolved simulation-time range for `clock_time(...)`.
fn validate_f64_range(start: Bound<f64>, end: Bound<f64>) -> (Bound<f64>, Bound<f64>) {
    for bound in [start, end] {
        if let Bound::Included(time) | Bound::Excluded(time) = bound {
            assert!(time.is_finite(), "time bound must be finite, got {time}");
        }
    }
    match (start, end) {
        (Bound::Included(start), Bound::Included(end)) => {
            assert!(start <= end, "time range start {start} is after end {end}");
        }
        (
            Bound::Included(start) | Bound::Excluded(start),
            Bound::Included(end) | Bound::Excluded(end),
        ) => {
            assert!(
                start < end,
                "time range start {start} must be before end {end}"
            );
        }
        _ => {}
    }
    (start, end)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ActiveWindow {
    start: Bound<Day>,
    end: Bound<Day>,
}

impl ActiveWindow {
    pub(super) const UNBOUNDED: Self = Self {
        start: Bound::Unbounded,
        end: Bound::Unbounded,
    };

    pub(super) fn from_range(range: impl ClockTimeRange) -> Self {
        let (start, end) = range.into_day_bounds();
        Self::new(start, end)
    }

    fn new(start: Bound<Day>, end: Bound<Day>) -> Self {
        for bound in [start, end] {
            if let Bound::Included(Day::DaysFromStart(t)) | Bound::Excluded(Day::DaysFromStart(t)) =
                bound
            {
                assert!(t.is_finite(), "time bound must be finite, got {t}");
            }
        }
        match (start, end) {
            (Bound::Included(Day::DaysFromStart(a)), Bound::Included(Day::DaysFromStart(b))) => {
                assert!(a <= b, "time range start {a} is after end {b}");
            }
            (
                Bound::Included(Day::DaysFromStart(a)) | Bound::Excluded(Day::DaysFromStart(a)),
                Bound::Included(Day::DaysFromStart(b)) | Bound::Excluded(Day::DaysFromStart(b)),
            ) => {
                assert!(a < b, "time range start {a} must be before end {b}");
            }
            (Bound::Included(Day::CalendarDate(a)), Bound::Included(Day::CalendarDate(b))) => {
                assert!(a <= b, "time range start {a} is after end {b}");
            }
            (Bound::Excluded(Day::CalendarDate(a)), Bound::Excluded(Day::CalendarDate(b))) => {
                assert!(
                    a.days_until(b) > 1,
                    "time range start {a} must be before end {b}"
                );
            }
            (
                Bound::Included(Day::CalendarDate(a)) | Bound::Excluded(Day::CalendarDate(a)),
                Bound::Included(Day::CalendarDate(b)) | Bound::Excluded(Day::CalendarDate(b)),
            ) => {
                assert!(a < b, "time range start {a} must be before end {b}");
            }
            (Bound::Included(Day::CalendarWeek(a)), Bound::Included(Day::CalendarWeek(b))) => {
                assert!(a <= b, "time range start {a} is after end {b}");
            }
            (
                Bound::Included(Day::CalendarWeek(a)) | Bound::Excluded(Day::CalendarWeek(a)),
                Bound::Included(Day::CalendarWeek(b)) | Bound::Excluded(Day::CalendarWeek(b)),
            ) => {
                assert!(a < b, "time range start {a} must be before end {b}");
            }
            _ => {}
        }
        Self { start, end }
    }

    pub(super) fn resolve<C: ContextBase>(&self, context: &C) -> (Bound<f64>, Bound<f64>) {
        let needs_calendar = matches!(
            self.start,
            Bound::Included(Day::CalendarDate(_) | Day::CalendarWeek(_))
                | Bound::Excluded(Day::CalendarDate(_) | Day::CalendarWeek(_))
        ) || matches!(
            self.end,
            Bound::Included(Day::CalendarDate(_) | Day::CalendarWeek(_))
                | Bound::Excluded(Day::CalendarDate(_) | Day::CalendarWeek(_))
        );
        let cx = if needs_calendar {
            calendar::calendar_context(context)
        } else {
            CalendarContext::default()
        };
        let start = resolve_start_bound(self.start, cx);
        let end = resolve_end_bound(self.end, cx);
        validate_f64_range(start, end)
    }
}

fn resolve_start_bound(bound: Bound<Day>, cx: CalendarContext) -> Bound<f64> {
    match bound {
        Bound::Unbounded => Bound::Unbounded,
        Bound::Included(Day::DaysFromStart(t)) => Bound::Included(t),
        Bound::Excluded(Day::DaysFromStart(t)) => Bound::Excluded(t),
        Bound::Included(day) => {
            let resolved = day
                .resolve(cx, FieldOptions::default())
                .unwrap_or_else(|err| panic!("invalid clock_time start {day}: {err}"));
            Bound::Included(resolved)
        }
        Bound::Excluded(day) => {
            let options = FieldOptions {
                inclusive: true,
                ..FieldOptions::default()
            };
            let resolved = day
                .resolve(cx, options)
                .unwrap_or_else(|err| panic!("invalid clock_time start {day}: {err}"));
            Bound::Included(resolved)
        }
    }
}

fn resolve_end_bound(bound: Bound<Day>, cx: CalendarContext) -> Bound<f64> {
    match bound {
        Bound::Unbounded => Bound::Unbounded,
        Bound::Included(Day::DaysFromStart(t)) => Bound::Included(t),
        Bound::Excluded(Day::DaysFromStart(t)) => Bound::Excluded(t),
        Bound::Excluded(day) => {
            let resolved = day
                .resolve(cx, FieldOptions::default())
                .unwrap_or_else(|err| panic!("invalid clock_time end {day}: {err}"));
            Bound::Excluded(resolved)
        }
        Bound::Included(day) => {
            let options = FieldOptions {
                inclusive: true,
                ..FieldOptions::default()
            };
            let resolved = day
                .resolve(cx, options)
                .unwrap_or_else(|err| panic!("invalid clock_time end {day}: {err}"));
            Bound::Excluded(resolved)
        }
    }
}

pub(super) fn effective_from(active: (Bound<f64>, Bound<f64>), now: f64) -> f64 {
    match active.0 {
        Bound::Included(start) | Bound::Excluded(start) => start.max(now),
        Bound::Unbounded => now,
    }
}

/// A simulation-time (`f64`) or calendar ([`Date`], [`Week`], [`Day`]) range
/// accepted by [`TransmissionModifier::clock_time`] and
/// [`ItineraryModifier::clock_time`](crate::core_epi::ItineraryModifier::clock_time).
///
/// - `f64` ranges use simulation days directly (`10.0..60.0`, `10.0..=60.0`,
///   `10.0..`, `..60.0`, `..`).
/// - [`Date`] ranges resolve against the context's start date
///   ([`ContextCalendarExt::set_start_date`](crate::calendar::ContextCalendarExt::set_start_date)):
///   `start..end` ends at the start of `end`, while `start..=end` covers all
///   of `end` (matching [`Date::end_of`]).
/// - [`Week`] ranges resolve against the context's start date and week system
///   ([`ContextCalendarExt::set_week_system`](crate::calendar::ContextCalendarExt::set_week_system)):
///   `start..end` ends at the start of `end`, while `start..=end` covers all
///   7 days of `end`.
/// - [`Day`] ranges resolve each bound according to its variant.
pub trait ClockTimeRange: sealed::Sealed {}

impl sealed::Sealed for RangeFull {
    fn into_day_bounds(self) -> (Bound<Day>, Bound<Day>) {
        (Bound::Unbounded, Bound::Unbounded)
    }
}
impl ClockTimeRange for RangeFull {}

macro_rules! impl_clock_time_ranges {
    ($bound:ty => $map:expr) => {
        impl_clock_time_ranges!(@one Range<$bound>, $map);
        impl_clock_time_ranges!(@one RangeInclusive<$bound>, $map);
        impl_clock_time_ranges!(@one RangeFrom<$bound>, $map);
        impl_clock_time_ranges!(@one RangeTo<$bound>, $map);
        impl_clock_time_ranges!(@one RangeToInclusive<$bound>, $map);
        impl_clock_time_ranges!(@one (Bound<$bound>, Bound<$bound>), $map);
    };
    (@one $ty:ty, $map:expr) => {
        impl sealed::Sealed for $ty {
            fn into_day_bounds(self) -> (Bound<Day>, Bound<Day>) {
                let map: fn(&_) -> Day = $map;
                let start = match self.start_bound() {
                    Bound::Included(v) => Bound::Included(map(v)),
                    Bound::Excluded(v) => Bound::Excluded(map(v)),
                    Bound::Unbounded => Bound::Unbounded,
                };
                let end = match self.end_bound() {
                    Bound::Included(v) => Bound::Included(map(v)),
                    Bound::Excluded(v) => Bound::Excluded(map(v)),
                    Bound::Unbounded => Bound::Unbounded,
                };
                (start, end)
            }
        }
        impl ClockTimeRange for $ty {}
    };
}

impl_clock_time_ranges!(f64 => |&t| Day::DaysFromStart(t));
impl_clock_time_ranges!(Date => |&d| Day::CalendarDate(d));
impl_clock_time_ranges!(Week => |&w| Day::CalendarWeek(w));
impl_clock_time_ranges!(Day => |&d| d);

/// What a modifier or policy does to the people it applies to: a factor on
/// infectiousness, on susceptibility, or both, optionally gated by a
/// simulation-time or calendar window and predicates over the person and place.
///
/// `E`, `D`, and `R` are the model's `Entity`, `Details`, and `Place`,
/// inferred at the `set_modifier` or `set_policy` call site.
pub struct TransmissionModifier<E: Entity, D = (), R = ()> {
    pub(super) infectiousness: Option<Factor<E, ()>>,
    pub(super) susceptibility: Option<Factor<E, D>>,
    pub(super) active: ActiveWindow,
    pub(super) condition: Option<Condition<E, R>>,
    pub(super) group: Option<ModifierGroupSpec>,
    pub(super) priority: i32,
}

impl<E: Entity, D, R> Default for TransmissionModifier<E, D, R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Entity, D, R> Clone for TransmissionModifier<E, D, R> {
    fn clone(&self) -> Self {
        Self {
            infectiousness: self.infectiousness.clone(),
            susceptibility: self.susceptibility.clone(),
            active: self.active,
            condition: self.condition.clone(),
            group: self.group,
            priority: self.priority,
        }
    }
}

impl<E: Entity, D, R> fmt::Debug for TransmissionModifier<E, D, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransmissionModifier")
            .field("active", &self.active)
            .field("has_condition", &self.condition.is_some())
            .field("group", &self.group)
            .field("priority", &self.priority)
            .finish_non_exhaustive()
    }
}

impl<E: Entity, D, R> TransmissionModifier<E, D, R> {
    /// A modifier with no factors. Passing it to `set_modifier` or `set_policy`
    /// clears that entry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            infectiousness: None,
            susceptibility: None,
            active: ActiveWindow::UNBOUNDED,
            condition: None,
            group: None,
            priority: 0,
        }
    }

    /// A modifier typed for `M`'s `Entity`, `Details`, and `Place`, so chained
    /// `.when(...)` and `.when_place(...)` closures infer their argument types
    /// without explicit annotations.
    #[must_use]
    pub fn for_model<M: 'static>() -> Self
    where
        Context: InfectionManager<M, Entity = E, Details = D, Place = R>,
    {
        Self::new()
    }

    /// Assign this modifier to a [`ModifierGroup`] (declared with
    /// [`define_modifier_group!`](crate::define_modifier_group)) so collisions
    /// with other active modifiers in the same group resolve using the group's
    /// [`Combine`](crate::core_epi::Combine) rule instead of stacking.
    #[must_use]
    pub fn group<G: ModifierGroup>(mut self, group: G) -> Self {
        self.group = Some(ModifierGroupSpec {
            key: group.key(),
            combine: group.combine(),
        });
        self
    }

    /// Priority within a [`Combine::HighestPriority`](crate::core_epi::Combine::HighestPriority)
    /// group (default `0`). Higher values override lower values; a higher-priority
    /// entry with factor `1.0` cancels lower-priority entries in that group.
    #[must_use]
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Limit the modifier to times in `times`, accepting simulation days
    /// (`.clock_time(10.0..60.0)`) or calendar [`Date`], [`Week`], or [`Day`]
    /// ranges (`.clock_time(mar_15..=jun_01)`). Takes effect at the start of
    /// `times`, or now if later.
    #[must_use]
    pub fn clock_time(mut self, times: impl ClockTimeRange) -> Self {
        self.active = ActiveWindow::from_range(times);
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.infectiousness.is_none() && self.susceptibility.is_none()
    }
}

impl<E: Entity, D: 'static, R: 'static> TransmissionModifier<E, D, R> {
    /// Restrict this modifier to people for whom `predicate(context, person)`
    /// is `true`. Calling `when`, `when_property`, or `when_place` multiple
    /// times combines conditions with logical AND.
    #[must_use]
    pub fn when(mut self, predicate: impl Fn(&Context, EntityId<E>) -> bool + 'static) -> Self {
        let next = Rc::new(predicate);
        self.condition = Some(match self.condition {
            None => Condition::Person(next),
            Some(Condition::Person(prev)) => Condition::Person(Rc::new(move |ctx, person| {
                prev(ctx, person) && next(ctx, person)
            })),
            Some(Condition::Place(prev)) => Condition::Place(Rc::new(move |ctx, person, place| {
                prev(ctx, person, place) && next(ctx, person)
            })),
        });
        self
    }

    /// Restrict this modifier to people whose property `P` satisfies
    /// `predicate`. Calling `when`, `when_property`, or `when_place` multiple
    /// times combines conditions with logical AND.
    #[must_use]
    pub fn when_property<P>(self, predicate: impl Fn(P) -> bool + 'static) -> Self
    where
        P: Property<E>,
    {
        self.when(move |ctx, person| predicate(ctx.get_property::<E, P>(person)))
    }

    /// Restrict this modifier to contact attempts where
    /// `predicate(context, person, place)` is `true`. Modifiers with a place
    /// condition only apply during contact attempts (or reads with a place).
    /// Calling `when`, `when_property`, or `when_place` multiple times combines
    /// conditions with logical AND.
    #[must_use]
    pub fn when_place(
        mut self,
        predicate: impl Fn(&Context, EntityId<E>, &R) -> bool + 'static,
    ) -> Self {
        let next = Rc::new(predicate);
        self.condition = Some(match self.condition {
            None => Condition::Place(next),
            Some(Condition::Person(prev)) => {
                Condition::Place(Rc::new(move |ctx, person, place| {
                    prev(ctx, person) && next(ctx, person, place)
                }))
            }
            Some(Condition::Place(prev)) => Condition::Place(Rc::new(move |ctx, person, place| {
                prev(ctx, person, place) && next(ctx, person, place)
            })),
        });
        self
    }

    /// Constant or [`StepFn`] factor on infectiousness.
    #[must_use]
    pub fn infectiousness(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.infectiousness = Some(Factor::from_value("infectiousness", factor.into()));
        self
    }

    /// Dynamic infectiousness factor in `[0, 1]` computed from `(context, person, elapsed)`.
    #[must_use]
    pub fn infectiousness_fn(
        mut self,
        f: impl Fn(&Context, EntityId<E>, f64) -> f64 + 'static,
    ) -> Self {
        self.infectiousness = Some(Factor::checked_person_fn(
            "infectiousness",
            1.0,
            move |ctx, person, elapsed, _| f(ctx, person, elapsed),
        ));
        self
    }

    /// Constant or [`StepFn`] factor on susceptibility.
    #[must_use]
    pub fn susceptibility(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.susceptibility = Some(Factor::from_value("susceptibility", factor.into()));
        self
    }

    /// Dynamic susceptibility factor computed from `(context, person, elapsed, details)`.
    #[must_use]
    pub fn susceptibility_fn(
        mut self,
        f: impl Fn(&Context, EntityId<E>, f64, &D) -> f64 + 'static,
    ) -> Self {
        self.susceptibility = Some(Factor::checked_person_fn(
            "susceptibility",
            f64::INFINITY,
            f,
        ));
        self
    }
}
