//! What a modifier does to the people it is set on, see
//! [`InfectionManager::set_modifier`](crate::core_epi::InfectionManager::set_modifier).

use std::any::TypeId;
use std::fmt;
use std::ops::{Bound, RangeBounds};
use std::rc::Rc;

use crate::core_epi::regions::{RegionId, RegionPath};
use crate::core_epi::settings::SettingKind;
use crate::core_epi::step_fn::StepFn;
use crate::entity::{Entity, EntityId};
use crate::network::Network;
use crate::Context;

/// A factor that is a constant or a [`StepFn`] of the time since the
/// modifier took effect. Made from either with `into()`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierValue(Value);

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Constant(f64),
    Steps(StepFn),
}

impl ModifierValue {
    /// The largest value it ever takes.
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

/// A factor computed per read from the context, the person, the time since
/// the modifier took effect, and an argument `A` of the read (the infection
/// details for susceptibility, `()` for infectiousness).
type ModifierFn<E, A> = Rc<dyn Fn(&Context, EntityId<E>, f64, &A) -> f64>;

/// One side of a modifier: a constant, a step function or a closure, the
/// last two with the largest value they take.
pub(super) enum Factor<E: Entity, A> {
    Constant(f64),
    Steps { steps: StepFn, max: f64 },
    Fn { f: ModifierFn<E, A>, max: f64 },
}

impl<E: Entity, A> Clone for Factor<E, A> {
    fn clone(&self) -> Self {
        match self {
            Self::Constant(factor) => Self::Constant(*factor),
            Self::Steps { steps, max } => Self::Steps {
                steps: steps.clone(),
                max: *max,
            },
            Self::Fn { f, max } => Self::Fn {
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

    fn checked_fn(
        side: &'static str,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64, &A) -> f64 + 'static,
    ) -> Self {
        let checked = move |context: &Context, person: EntityId<E>, elapsed: f64, argument: &A| {
            let factor = f(context, person, elapsed, argument);
            debug_assert!(
                factor.is_finite() && (0.0..=max).contains(&factor),
                "{side} modifier must return finite values in [0, {max}], got {factor}"
            );
            factor
        };
        Self::Fn {
            f: Rc::new(checked),
            max,
        }
    }
}

impl<E: Entity, A> Factor<E, A> {
    /// The largest value it can take.
    pub(super) fn max(&self) -> f64 {
        match self {
            Self::Constant(factor) => *factor,
            Self::Steps { max, .. } | Self::Fn { max, .. } => *max,
        }
    }

    pub(super) fn is_neutral(&self) -> bool {
        matches!(self, Self::Constant(factor) if *factor == 1.0)
    }

    /// Its value `elapsed` after the modifier took effect.
    pub(super) fn at(
        &self,
        context: &Context,
        person: EntityId<E>,
        elapsed: f64,
        argument: &A,
    ) -> f64 {
        match self {
            Self::Constant(factor) => *factor,
            Self::Steps { steps, .. } => steps.at(elapsed),
            Self::Fn { f, .. } => f(context, person, elapsed, argument),
        }
    }
}

/// The contact structure an attempt goes through.
#[derive(Clone, Copy)]
pub(super) enum Through {
    /// A setting kind and index.
    Setting(TypeId, usize),
    /// A layer of a network, by index.
    Layer(TypeId, usize),
}

/// Where an attempt happens.
#[derive(Clone, Copy)]
pub(super) struct Attempt {
    pub(super) through: Through,
    /// The region of the setting group or edge and the regions it is
    /// inside.
    pub(super) place: RegionPath,
}

/// The settings and network layers a modifier is limited to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Limits {
    /// The setting kind and a bit per setting index.
    settings: Option<(TypeId, u8)>,
    /// The network and a bit per layer index.
    layers: Option<(TypeId, u64)>,
}

impl Limits {
    pub(super) fn is_limited(&self) -> bool {
        self.settings.is_some() || self.layers.is_some()
    }

    /// Whether a modifier with these limits covers an attempt through
    /// `through`. One with no limit of either sort covers both.
    pub(super) fn covers(&self, through: Through) -> bool {
        match through {
            Through::Setting(setting_kind, index) => match self.settings {
                Some((limited_to, mask)) => limited_to == setting_kind && mask & (1 << index) != 0,
                None => self.layers.is_none(),
            },
            Through::Layer(network, index) => match self.layers {
                Some((limited_to, mask)) => limited_to == network && mask & (1 << index) != 0,
                None => self.settings.is_none(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Scope {
    Everywhere,
    /// People who live in one of these regions.
    Residents(Vec<RegionId>),
    /// Attempts in a setting group or along an edge located in one of these
    /// regions.
    Places(Vec<RegionId>),
}

/// What a modifier set with
/// [`set_modifier`](crate::core_epi::InfectionManager::set_modifier) does to
/// the person or the people it is set on: a factor on their infectiousness,
/// one on their susceptibility, or both. It can be limited to a window of
/// simulation time, to the residents of some regions, and to attempts in
/// some regions, kinds of setting or network layers.
///
/// `E` and `D` are the model's entity and infection details. Both are
/// inferred where the modifier is passed to `set_modifier`.
pub struct TransmissionModifier<E: Entity, D = ()> {
    pub(super) infectiousness: Option<Factor<E, ()>>,
    pub(super) susceptibility: Option<Factor<E, D>>,
    pub(super) active: (Bound<f64>, Bound<f64>),
    pub(super) infection_scoped: bool,
    pub(super) limits: Limits,
    pub(super) scope: Scope,
}

impl<E: Entity, D> Default for TransmissionModifier<E, D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Entity, D> Clone for TransmissionModifier<E, D> {
    fn clone(&self) -> Self {
        Self {
            infectiousness: self.infectiousness.clone(),
            susceptibility: self.susceptibility.clone(),
            active: self.active,
            infection_scoped: self.infection_scoped,
            limits: self.limits,
            scope: self.scope.clone(),
        }
    }
}

impl<E: Entity, D> fmt::Debug for TransmissionModifier<E, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransmissionModifier")
            .field("active", &self.active)
            .field("infection_scoped", &self.infection_scoped)
            .field("limits", &self.limits)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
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

impl<E: Entity, D> TransmissionModifier<E, D> {
    /// A modifier with no factors. Setting it clears the modifier.
    #[must_use]
    pub fn new() -> Self {
        Self {
            infectiousness: None,
            susceptibility: None,
            active: (Bound::Unbounded, Bound::Unbounded),
            infection_scoped: false,
            limits: Limits::default(),
            scope: Scope::Everywhere,
        }
    }

    /// Limit the modifier to simulation times in `times`, e.g.
    /// `.clock_time(10.0..60.0)`. It takes effect at the start of `times`,
    /// or when it is set if that is later.
    ///
    /// # Panics
    ///
    /// If either bound is not finite, or if the start is after the end (or
    /// equal when either bound is excluded).
    #[must_use]
    pub fn clock_time(mut self, times: impl RangeBounds<f64>) -> Self {
        self.active = parse_time_range(times);
        self
    }

    /// Tie a modifier set on one person to their current infection: nothing
    /// is set if they were never infected, it starts only if they are still
    /// infectious with that infection when a future
    /// [`clock_time`](Self::clock_time) window opens, and it ends on
    /// reinfection. Setting it on a query panics.
    #[must_use]
    pub fn for_current_infection(mut self) -> Self {
        self.infection_scoped = true;
        self
    }

    /// Cover only people whose region, set with
    /// [`set_region`](crate::core_epi::RegionsExt::set_region), is one of
    /// `regions` or inside one, for a modifier set on a query (setting it on
    /// one person panics). Each region is an entry of its own: setting the
    /// modifier again for one of them replaces that one, and where entries
    /// for nested regions (or everywhere) are active under the same kind and
    /// property list, the most specific region wins.
    ///
    /// # Panics
    ///
    /// If [`in_regions`](Self::in_regions) was given too.
    #[must_use]
    pub fn for_residents_of(mut self, regions: impl IntoIterator<Item = RegionId>) -> Self {
        assert!(
            !matches!(self.scope, Scope::Places(_)),
            "a modifier is for the residents of regions or for attempts in regions, not both"
        );
        self.scope = Scope::Residents(regions.into_iter().collect());
        self
    }

    /// Limit both factors to attempts in a setting group located, with
    /// [`set_setting_group_region`](crate::core_epi::SettingsExt::set_setting_group_region),
    /// in one of `regions` or inside one, or along a network edge the model
    /// places there. The model reads them as for
    /// [`in_settings`](Self::in_settings).
    ///
    /// # Panics
    ///
    /// If [`for_residents_of`](Self::for_residents_of) was given too.
    #[must_use]
    pub fn in_regions(mut self, regions: impl IntoIterator<Item = RegionId>) -> Self {
        assert!(
            !matches!(self.scope, Scope::Residents(_)),
            "a modifier is for the residents of regions or for attempts in regions, not both"
        );
        self.scope = Scope::Places(regions.into_iter().collect());
        self
    }

    /// Limit both factors to attempts in `settings`. The model then reads
    /// them itself, see
    /// [`setting_infectiousness_modifier`](crate::core_epi::InfectionManager::setting_infectiousness_modifier).
    #[must_use]
    pub fn in_settings<S: SettingKind<Entity = E>>(
        mut self,
        settings: impl IntoIterator<Item = S>,
    ) -> Self {
        let mut mask = 0u8;
        for setting in settings {
            mask |= 1 << setting.index();
        }
        assert!(mask != 0, "in_settings needs at least one setting");
        self.limits.settings = Some((TypeId::of::<S>(), mask));
        self
    }

    /// Limit both factors to attempts along an edge of `layers` of a
    /// [network](crate::network). The model then reads them itself, see
    /// [`layer_infectiousness_modifier`](crate::core_epi::InfectionManager::layer_infectiousness_modifier).
    /// With [`in_settings`](Self::in_settings) too, it covers attempts in
    /// either.
    ///
    /// # Panics
    ///
    /// If a layer's index is 64 or more.
    #[must_use]
    pub fn in_layers<N: Network<Entity = E>>(
        mut self,
        layers: impl IntoIterator<Item = N>,
    ) -> Self {
        let mut mask = 0u64;
        for layer in layers {
            assert!(
                layer.layer() < 64,
                "in_layers covers a network's first 64 layers"
            );
            mask |= 1 << layer.layer();
        }
        assert!(mask != 0, "in_layers needs at least one layer");
        self.limits.layers = Some((TypeId::of::<N>(), mask));
        self
    }

    /// Whether neither side has a factor.
    pub(super) fn is_empty(&self) -> bool {
        self.infectiousness.is_none() && self.susceptibility.is_none()
    }

    /// Whether it is read per attempt, by the setting and layer methods, and
    /// not in the general multipliers and the forecast.
    pub(super) fn is_per_attempt(&self) -> bool {
        self.limits.is_limited() || matches!(self.scope, Scope::Places(_))
    }

    /// When it takes effect if set at `now`.
    pub(super) fn effective_from(&self, now: f64) -> f64 {
        match self.active.0 {
            Bound::Included(start) | Bound::Excluded(start) => start.max(now),
            Bound::Unbounded => now,
        }
    }

    pub(super) fn assert_valid(&self) {
        if !self.is_per_attempt() {
            return;
        }
        if let Some(infectiousness) = &self.infectiousness {
            let max = infectiousness.max();
            assert!(
                max <= 1.0,
                "an infectiousness modifier limited to settings, layers or attempts in regions \
                 must stay at or below 1, got {max}"
            );
        }
    }
}

impl<E: Entity, D: 'static> TransmissionModifier<E, D> {
    /// Factor on infectiousness: a finite non-negative constant or a
    /// [`StepFn`] of the time since the modifier took effect.
    ///
    /// # Panics
    ///
    /// If any factor is not finite or is negative.
    #[must_use]
    pub fn infectiousness(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.infectiousness = Some(Factor::from_value("infectiousness", factor.into()));
        self
    }

    /// Infectiousness factor in `[0, 1]` computed at every read from the
    /// context, the person, and the time since the modifier took effect.
    #[must_use]
    pub fn infectiousness_fn(
        self,
        f: impl Fn(&Context, EntityId<E>, f64) -> f64 + 'static,
    ) -> Self {
        self.infectiousness_fn_with_max(1.0, f)
    }

    /// As [`infectiousness_fn`](Self::infectiousness_fn) for a function
    /// returning values in `[0, max]`. Everyone it can cover is forecast at
    /// `max`, so a loose `max` costs rejected proposals.
    ///
    /// # Panics
    ///
    /// If `max` is not finite or is negative.
    #[must_use]
    pub fn infectiousness_fn_with_max(
        mut self,
        max: f64,
        f: impl Fn(&Context, EntityId<E>, f64) -> f64 + 'static,
    ) -> Self {
        assert!(
            max.is_finite() && max >= 0.0,
            "infectiousness modifier factor must be finite and non-negative, got {max}"
        );
        self.infectiousness = Some(Factor::checked_fn(
            "infectiousness",
            max,
            move |context, person, elapsed, _| f(context, person, elapsed),
        ));
        self
    }

    /// Factor on susceptibility: a finite non-negative constant or a
    /// [`StepFn`] of the time since the modifier took effect.
    ///
    /// # Panics
    ///
    /// If any factor is not finite or is negative.
    #[must_use]
    pub fn susceptibility(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.susceptibility = Some(Factor::from_value("susceptibility", factor.into()));
        self
    }

    /// Susceptibility factor computed at every read from the context, the
    /// person, the time since the modifier took effect, and the
    /// [details](crate::core_epi::InfectionManager::Details) of the attempt,
    /// e.g. protection that depends on the variant.
    #[must_use]
    pub fn susceptibility_fn(
        mut self,
        f: impl Fn(&Context, EntityId<E>, f64, &D) -> f64 + 'static,
    ) -> Self {
        self.susceptibility = Some(Factor::checked_fn("susceptibility", f64::INFINITY, f));
        self
    }
}
