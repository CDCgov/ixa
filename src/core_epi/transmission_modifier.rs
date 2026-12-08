//! Builder for infectiousness and susceptibility modifiers and policies,
//! installed with [`InfectionManager::set_modifier`](crate::core_epi::InfectionManager::set_modifier)
//! and [`InfectionManager::set_policy`](crate::core_epi::InfectionManager::set_policy).

use std::fmt;
use std::ops::{Bound, RangeBounds};
use std::rc::Rc;

use crate::core_epi::modifier_kinds::{ModifierGroup, ModifierGroupSpec};
use crate::core_epi::step_fn::StepFn;
use crate::entity::{Entity, EntityId};
use crate::Context;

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
type PlaceFactorFn<E, A, R> = Rc<dyn Fn(&Context, EntityId<E>, f64, &A, &R) -> f64>;

/// One side of a modifier: a constant, a step function, a person closure, or a
/// place closure.
pub(super) enum Factor<E: Entity, A, R> {
    Constant(f64),
    Steps { steps: StepFn, max: f64 },
    PersonFn { f: PersonFactorFn<E, A>, max: f64 },
    PlaceFn { f: PlaceFactorFn<E, A, R>, max: f64 },
}

impl<E: Entity, A, R> Clone for Factor<E, A, R> {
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
            Self::PlaceFn { f, max } => Self::PlaceFn {
                f: Rc::clone(f),
                max: *max,
            },
        }
    }
}

impl<E: Entity, A: 'static, R: 'static> Factor<E, A, R> {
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
            debug_assert!(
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

    fn checked_place_fn(
        side: &'static str,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64, &A, &R) -> f64 + 'static,
    ) -> Self {
        let checked =
            move |context: &Context, person: EntityId<E>, elapsed: f64, arg: &A, place: &R| {
                let factor = f(context, person, elapsed, arg, place);
                debug_assert!(
                    factor.is_finite() && (0.0..=max).contains(&factor),
                    "{side} modifier must return finite values in [0, {max}], got {factor}"
                );
                factor
            };
        Self::PlaceFn {
            f: Rc::new(checked),
            max,
        }
    }
}

impl<E: Entity, A, R> Factor<E, A, R> {
    pub(super) fn max(&self) -> f64 {
        match self {
            Self::Constant(factor) => *factor,
            Self::Steps { max, .. } | Self::PersonFn { max, .. } | Self::PlaceFn { max, .. } => {
                *max
            }
        }
    }

    pub(super) fn needs_place(&self) -> bool {
        matches!(self, Self::PlaceFn { .. })
    }

    /// Evaluate the factor at `elapsed` since it took effect. Returns `None` if
    /// this factor requires a place and none was supplied.
    pub(super) fn eval(
        &self,
        context: &Context,
        person: EntityId<E>,
        elapsed: f64,
        arg: &A,
        place: Option<&R>,
    ) -> Option<f64> {
        match self {
            Self::Constant(factor) => Some(*factor),
            Self::Steps { steps, .. } => Some(steps.at(elapsed)),
            Self::PersonFn { f, .. } => Some(f(context, person, elapsed, arg)),
            Self::PlaceFn { f, .. } => {
                let place = place?;
                Some(f(context, person, elapsed, arg, place))
            }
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

/// Validates a simulation-time range for `clock_time(...)`.
pub(super) fn parse_time_range(times: impl RangeBounds<f64>) -> (Bound<f64>, Bound<f64>) {
    let start = times.start_bound().cloned();
    let end = times.end_bound().cloned();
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

/// What a modifier or policy does to the people it applies to: a factor on
/// infectiousness, on susceptibility, or both, optionally gated by a
/// simulation-time window and predicates over the person and place.
///
/// `E`, `D`, and `R` are the model's `Entity`, `Details`, and `Place`,
/// inferred at the `set_modifier` or `set_policy` call site.
pub struct TransmissionModifier<E: Entity, D = (), R = ()> {
    pub(super) infectiousness: Option<Factor<E, (), R>>,
    pub(super) susceptibility: Option<Factor<E, D, R>>,
    pub(super) active: (Bound<f64>, Bound<f64>),
    pub(super) active_infection: Option<(Bound<f64>, Bound<f64>)>,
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
            active_infection: self.active_infection,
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
            .field("active_infection", &self.active_infection)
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
            active: (Bound::Unbounded, Bound::Unbounded),
            active_infection: None,
            condition: None,
            group: None,
            priority: 0,
        }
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

    /// Limit the modifier to simulation times in `times`, e.g.
    /// `.clock_time(10.0..60.0)`. Takes effect at the start of `times`, or now
    /// if later.
    #[must_use]
    pub fn clock_time(mut self, times: impl RangeBounds<f64>) -> Self {
        self.active = parse_time_range(times);
        self
    }

    /// Limit the modifier to times since the person's current infection in
    /// `times`, e.g. `.infection_time(1.0..6.0)`. Does not apply to uninfected
    /// people. When set, `StepFn` and closure `elapsed` time are measured from
    /// the start of `times` (or infection time if unbounded below).
    ///
    /// # Panics
    ///
    /// If any bound is negative or not finite, or if the start is after the end.
    #[must_use]
    pub fn infection_time(mut self, times: impl RangeBounds<f64>) -> Self {
        let range = parse_time_range(times);
        for bound in [range.0, range.1] {
            if let Bound::Included(time) | Bound::Excluded(time) = bound {
                assert!(
                    time >= 0.0,
                    "infection_time bound must be non-negative, got {time}"
                );
            }
        }
        self.active_infection = Some(range);
        self
    }

    pub(super) fn effective_from(&self, now: f64) -> f64 {
        match self.active.0 {
            Bound::Included(start) | Bound::Excluded(start) => start.max(now),
            Bound::Unbounded => now,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.infectiousness.is_none() && self.susceptibility.is_none()
    }
}

impl<E: Entity, D: 'static, R: 'static> TransmissionModifier<E, D, R> {
    /// Restrict this modifier to people for whom `predicate(context, person)`
    /// is `true`. Calling `when` or `when_place` multiple times combines
    /// conditions with logical AND.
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

    /// Restrict this modifier to contact attempts where
    /// `predicate(context, person, place)` is `true`. Modifiers with a place
    /// condition only apply during contact attempts (or reads with a place).
    /// Calling `when` or `when_place` multiple times combines conditions with
    /// logical AND.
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
        self,
        f: impl Fn(&Context, EntityId<E>, f64) -> f64 + 'static,
    ) -> Self {
        self.infectiousness_fn_with_max(1.0, f)
    }

    /// Dynamic infectiousness factor in `[0, max]` computed from `(context, person, elapsed)`.
    #[must_use]
    pub fn infectiousness_fn_with_max(
        mut self,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64) -> f64 + 'static,
    ) -> Self {
        assert!(
            max.is_finite() && max >= 0.0,
            "infectiousness modifier max must be finite and non-negative, got {max}"
        );
        self.infectiousness = Some(Factor::checked_person_fn(
            "infectiousness",
            max,
            move |ctx, person, elapsed, _| f(ctx, person, elapsed),
        ));
        self
    }

    /// Dynamic infectiousness factor in `[0, 1]` computed from
    /// `(context, person, elapsed, place)`. Only applies when a place is present.
    #[must_use]
    pub fn infectiousness_place_fn(
        self,
        f: impl Fn(&Context, EntityId<E>, f64, &R) -> f64 + 'static,
    ) -> Self {
        self.infectiousness_place_fn_with_max(1.0, f)
    }

    /// Dynamic infectiousness factor in `[0, max]` computed from
    /// `(context, person, elapsed, place)`. Only applies when a place is present.
    #[must_use]
    pub fn infectiousness_place_fn_with_max(
        mut self,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64, &R) -> f64 + 'static,
    ) -> Self {
        assert!(
            max.is_finite() && max >= 0.0,
            "infectiousness modifier max must be finite and non-negative, got {max}"
        );
        self.infectiousness = Some(Factor::checked_place_fn(
            "infectiousness",
            max,
            move |ctx, person, elapsed, _, place| f(ctx, person, elapsed, place),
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

    /// Dynamic susceptibility factor computed from
    /// `(context, person, elapsed, details, place)`. Only applies when a place
    /// is present.
    #[must_use]
    pub fn susceptibility_place_fn(
        mut self,
        f: impl Fn(&Context, EntityId<E>, f64, &D, &R) -> f64 + 'static,
    ) -> Self {
        self.susceptibility = Some(Factor::checked_place_fn("susceptibility", f64::INFINITY, f));
        self
    }
}
