//! Composable modifiers and policies on a person's [`Itinerary`], installed
//! with [`SettingsExt::set_itinerary_modifier`](crate::core_epi::SettingsExt::set_itinerary_modifier)
//! and [`SettingsExt::set_itinerary_policy`](crate::core_epi::SettingsExt::set_itinerary_policy).

use std::any::TypeId;
use std::fmt;
use std::ops::{Bound, RangeBounds};
use std::rc::Rc;

use smallvec::SmallVec;

use crate::core_epi::modifier_kinds::{
    Combine, ModifierGroup, ModifierGroupKey, ModifierKey, ModifierKind,
};
use crate::core_epi::settings::{Itinerary, SettingKind, UnsubscribeFn};
use crate::core_epi::transmission_modifier::parse_time_range;
use crate::entity::property::Property;
use crate::entity::{ContextEntitiesExt, Entity, EntityId};
use crate::Context;

/// Handle returned by
/// [`SettingsExt::set_itinerary_modifier`](crate::core_epi::SettingsExt::set_itinerary_modifier)
/// identifying that specific per-person installation. Pass it to
/// [`SettingsExt::clear_itinerary_modifier`](crate::core_epi::SettingsExt::clear_itinerary_modifier)
/// to remove only that installation without affecting newer replacements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItineraryModifierHandle(pub(super) Option<PersonItineraryModifierRef>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PersonItineraryModifierRef {
    pub(super) setting: TypeId,
    pub(super) person: usize,
    pub(super) key: ModifierKey,
    pub(super) generation: u32,
}

impl ItineraryModifierHandle {
    pub(super) const EMPTY: Self = Self(None);

    pub(super) fn new<S: SettingKind>(person: usize, key: ModifierKey, generation: u32) -> Self {
        Self(Some(PersonItineraryModifierRef {
            setting: TypeId::of::<S>(),
            person,
            key,
            generation,
        }))
    }
}

/// What [`SettingsExt::clear_itinerary_modifier`](crate::core_epi::SettingsExt::clear_itinerary_modifier)
/// clears: either all per-person entries of a kind or one [`ItineraryModifierHandle`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum ClearItineraryModifierTarget {
    Kind(ModifierKey),
    Handle(ItineraryModifierHandle),
}

/// What can be passed to
/// [`SettingsExt::clear_itinerary_modifier`](crate::core_epi::SettingsExt::clear_itinerary_modifier):
/// a [`ModifierKind`] (clearing that kind on every person) or an
/// [`ItineraryModifierHandle`] (clearing only that installation).
pub trait ClearItineraryModifier: Copy + 'static {
    #[doc(hidden)]
    fn clear_itinerary_modifier_target(self) -> ClearItineraryModifierTarget;
}

impl ClearItineraryModifier for ItineraryModifierHandle {
    fn clear_itinerary_modifier_target(self) -> ClearItineraryModifierTarget {
        ClearItineraryModifierTarget::Handle(self)
    }
}

impl<K: ModifierKind> ClearItineraryModifier for K {
    fn clear_itinerary_modifier_target(self) -> ClearItineraryModifierTarget {
        ClearItineraryModifierTarget::Kind(self.key())
    }
}

/// Handle returned by
/// [`SettingsExt::set_itinerary_policy`](crate::core_epi::SettingsExt::set_itinerary_policy)
/// identifying that specific policy installation. Pass it to
/// [`SettingsExt::clear_itinerary_policy`](crate::core_epi::SettingsExt::clear_itinerary_policy)
/// to remove only that installation without affecting newer replacements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItineraryPolicyHandle(pub(super) Option<ItineraryPolicyRef>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ItineraryPolicyRef {
    pub(super) setting: TypeId,
    pub(super) key: ModifierKey,
    pub(super) generation: u32,
}

impl ItineraryPolicyHandle {
    pub(super) const EMPTY: Self = Self(None);

    pub(super) fn new<S: SettingKind>(key: ModifierKey, generation: u32) -> Self {
        Self(Some(ItineraryPolicyRef {
            setting: TypeId::of::<S>(),
            key,
            generation,
        }))
    }
}

/// What [`SettingsExt::clear_itinerary_policy`](crate::core_epi::SettingsExt::clear_itinerary_policy)
/// clears: either a policy kind or one [`ItineraryPolicyHandle`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum ClearItineraryPolicyTarget {
    Kind(ModifierKey),
    Handle(ItineraryPolicyHandle),
}

/// What can be passed to
/// [`SettingsExt::clear_itinerary_policy`](crate::core_epi::SettingsExt::clear_itinerary_policy):
/// a [`ModifierKind`] or an [`ItineraryPolicyHandle`].
pub trait ClearItineraryPolicy: Copy + 'static {
    #[doc(hidden)]
    fn clear_itinerary_policy_target(self) -> ClearItineraryPolicyTarget;
}

impl ClearItineraryPolicy for ItineraryPolicyHandle {
    fn clear_itinerary_policy_target(self) -> ClearItineraryPolicyTarget {
        ClearItineraryPolicyTarget::Handle(self)
    }
}

impl<K: ModifierKind> ClearItineraryPolicy for K {
    fn clear_itinerary_policy_target(self) -> ClearItineraryPolicyTarget {
        ClearItineraryPolicyTarget::Kind(self.key())
    }
}

type PersonPredicate<E> = Rc<dyn Fn(&Context, EntityId<E>) -> bool>;
type TransformFn<S> = Rc<
    dyn Fn(
        &Context,
        EntityId<<S as SettingKind>::Entity>,
        Option<Itinerary<S>>,
    ) -> Option<Itinerary<S>>,
>;
type PropertyWatchFactory<E> = Rc<dyn Fn(&mut Context, u64, Option<EntityId<E>>) -> UnsubscribeFn>;

struct PropertyClauseSpec<E: Entity> {
    eval: PersonPredicate<E>,
    install: PropertyWatchFactory<E>,
}

impl<E: Entity> Clone for PropertyClauseSpec<E> {
    fn clone(&self) -> Self {
        Self {
            eval: Rc::clone(&self.eval),
            install: Rc::clone(&self.install),
        }
    }
}

pub(super) enum ItineraryOp<S: SettingKind> {
    Redirect {
        from: S,
        targets: SmallVec<[(S, f64); 2]>,
    },
    Exclude(u8),
    Restrict(u8),
    Scale(S, f64),
    Replace(Itinerary<S>),
    Clear,
    Transform(TransformFn<S>),
}

impl<S: SettingKind> Clone for ItineraryOp<S> {
    fn clone(&self) -> Self {
        match self {
            Self::Redirect { from, targets } => Self::Redirect {
                from: *from,
                targets: targets.clone(),
            },
            Self::Exclude(mask) => Self::Exclude(*mask),
            Self::Restrict(mask) => Self::Restrict(*mask),
            Self::Scale(setting, factor) => Self::Scale(*setting, *factor),
            Self::Replace(itinerary) => Self::Replace(*itinerary),
            Self::Clear => Self::Clear,
            Self::Transform(f) => Self::Transform(Rc::clone(f)),
        }
    }
}

impl<S: SettingKind> ItineraryOp<S> {
    fn apply(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        current: Option<Itinerary<S>>,
    ) -> Option<Itinerary<S>> {
        match self {
            Self::Redirect { from, targets } => {
                current.map(|itinerary| itinerary.redirect(*from, targets.iter().copied()))
            }
            Self::Exclude(mask) => {
                current.and_then(|itinerary| itinerary.restrict(|s| mask & (1 << s.index()) == 0))
            }
            Self::Restrict(mask) => {
                current.and_then(|itinerary| itinerary.restrict(|s| mask & (1 << s.index()) != 0))
            }
            Self::Scale(setting, factor) => {
                current.and_then(|itinerary| itinerary.scale(*setting, *factor))
            }
            Self::Replace(itinerary) => Some(*itinerary),
            Self::Clear => None,
            Self::Transform(f) => f(context, person, current),
        }
    }
}

/// A composable transformation on a person's [`Itinerary`], optionally gated by
/// a simulation-time window and person predicates.
///
/// Multiple active itinerary modifiers apply in ascending `.priority(...)`
/// order (policies before per-person modifiers on equal priority, then in
/// installation order), so higher-priority modifiers run last and override
/// lower-priority ones. Entries sharing a [`ModifierGroup`] (declared with
/// [`define_modifier_group!`](crate::define_modifier_group) using
/// [`Combine::HighestPriority`]) resolve so only the highest-priority active
/// entries in that group run.
pub struct ItineraryModifier<S: SettingKind> {
    pub(super) steps: SmallVec<[ItineraryOp<S>; 2]>,
    pub(super) active: (Bound<f64>, Bound<f64>),
    pub(super) condition: Option<PersonPredicate<S::Entity>>,
    property_clauses: SmallVec<[PropertyClauseSpec<S::Entity>; 1]>,
    pub(super) group: Option<ModifierGroupKey>,
    pub(super) priority: i32,
}

impl<S: SettingKind> Default for ItineraryModifier<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: SettingKind> Clone for ItineraryModifier<S> {
    fn clone(&self) -> Self {
        Self {
            steps: self.steps.clone(),
            active: self.active,
            condition: self.condition.clone(),
            property_clauses: self.property_clauses.clone(),
            group: self.group,
            priority: self.priority,
        }
    }
}

impl<S: SettingKind> fmt::Debug for ItineraryModifier<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItineraryModifier")
            .field("steps", &self.steps.len())
            .field("active", &self.active)
            .field(
                "has_condition",
                &(self.condition.is_some() || !self.property_clauses.is_empty()),
            )
            .field("group", &self.group)
            .field("priority", &self.priority)
            .finish_non_exhaustive()
    }
}

impl<S: SettingKind> ItineraryModifier<S> {
    /// An empty itinerary modifier. Passing it with no `.group(...)` to
    /// `set_itinerary_modifier` or `set_itinerary_policy` clears that entry.
    /// Combining it with `.group(Group)` and a higher `.priority(...)` creates
    /// a no-op exemption that cancels lower-priority entries in that group.
    #[must_use]
    pub fn new() -> Self {
        Self {
            steps: SmallVec::new(),
            active: (Bound::Unbounded, Bound::Unbounded),
            condition: None,
            property_clauses: SmallVec::new(),
            group: None,
            priority: 0,
        }
    }

    /// Redirect shares of `from` to `targets`, moving `ratio(from) * fraction`
    /// from `from` to each `target`. Target fractions must be finite,
    /// non-negative, and sum to at most `1.0`.
    ///
    /// # Panics
    ///
    /// If any target fraction is negative or not finite, or their sum exceeds `1.0`.
    #[must_use]
    pub fn redirect(mut self, from: S, targets: impl IntoIterator<Item = (S, f64)>) -> Self {
        let mut collected: SmallVec<[(S, f64); 2]> = SmallVec::new();
        let mut total = 0.0;
        for (target, fraction) in targets {
            assert!(
                fraction.is_finite() && fraction >= 0.0,
                "redirect fraction for {target:?} must be finite and non-negative, got {fraction}"
            );
            total += fraction;
            collected.push((target, fraction));
        }
        assert!(
            total <= 1.0 + 1e-12,
            "redirect fractions from {from:?} sum to {total} (> 1.0)"
        );
        self.steps.push(ItineraryOp::Redirect {
            from,
            targets: collected,
        });
        self
    }

    /// Drop every setting kind in `settings` and renormalize the remaining
    /// kinds. Produces no active settings (`None`) if every kind is dropped.
    #[must_use]
    pub fn exclude(mut self, settings: impl IntoIterator<Item = S>) -> Self {
        let mut mask = 0u8;
        for setting in settings {
            mask |= 1 << setting.index();
        }
        self.steps.push(ItineraryOp::Exclude(mask));
        self
    }

    /// Keep only setting kinds in `settings` and renormalize their shares.
    /// Produces no active settings (`None`) if none of the kept kinds had a
    /// positive share.
    #[must_use]
    pub fn restrict(mut self, settings: impl IntoIterator<Item = S>) -> Self {
        let mut mask = 0u8;
        for setting in settings {
            mask |= 1 << setting.index();
        }
        self.steps.push(ItineraryOp::Restrict(mask));
        self
    }

    /// Multiply `setting`'s share by `factor` (finite and non-negative) and
    /// renormalize. Produces `None` if all remaining shares become `0.0`.
    ///
    /// # Panics
    ///
    /// If `factor` is negative or not finite.
    #[must_use]
    pub fn scale(mut self, setting: S, factor: f64) -> Self {
        assert!(
            factor.is_finite() && factor >= 0.0,
            "scale factor for {setting:?} must be finite and non-negative, got {factor}"
        );
        self.steps.push(ItineraryOp::Scale(setting, factor));
        self
    }

    /// Replace the current itinerary outright with `itinerary`.
    #[must_use]
    pub fn replace(mut self, itinerary: Itinerary<S>) -> Self {
        self.steps.push(ItineraryOp::Replace(itinerary));
        self
    }

    /// Clear all settings (complete isolation: zero share and zero contacts
    /// everywhere unless a higher-priority modifier replaces the itinerary).
    #[must_use]
    pub fn clear(mut self) -> Self {
        self.steps.push(ItineraryOp::Clear);
        self
    }

    /// Apply a custom transformation to `(context, person, current_itinerary)`.
    #[must_use]
    pub fn transform(
        mut self,
        f: impl Fn(&Context, EntityId<S::Entity>, Option<Itinerary<S>>) -> Option<Itinerary<S>>
            + 'static,
    ) -> Self {
        self.steps.push(ItineraryOp::Transform(Rc::new(f)));
        self
    }

    /// Limit this modifier to simulation times in `times`, e.g.
    /// `.clock_time(10.0..60.0)`. Does not schedule plans or keep the
    /// simulation running.
    #[must_use]
    pub fn clock_time(mut self, times: impl RangeBounds<f64>) -> Self {
        self.active = parse_time_range(times);
        self
    }

    /// Restrict this modifier to people for whom `predicate(context, person)`
    /// is `true`. Calling `when` or `when_property` multiple times combines
    /// conditions with logical AND.
    ///
    /// For predicates that depend on a mutable entity property, prefer
    /// [`when_property`](Self::when_property) so group participation caches
    /// update synchronously when that property changes.
    #[must_use]
    pub fn when(
        mut self,
        predicate: impl Fn(&Context, EntityId<S::Entity>) -> bool + 'static,
    ) -> Self {
        let next = Rc::new(predicate);
        self.condition = Some(match self.condition {
            None => next,
            Some(prev) => Rc::new(move |ctx, person| prev(ctx, person) && next(ctx, person)),
        });
        self
    }

    /// Restrict this modifier to people whose property `P` satisfies
    /// `predicate`, synchronously keeping cached group participation totals up
    /// to date whenever `P` changes (including derived properties).
    #[must_use]
    pub fn when_property<P>(mut self, predicate: impl Fn(P) -> bool + 'static) -> Self
    where
        P: Property<S::Entity>,
    {
        let pred = Rc::new(predicate);
        let pred_eval = Rc::clone(&pred);
        let eval: PersonPredicate<S::Entity> =
            Rc::new(move |ctx, person| pred_eval(ctx.get_property::<S::Entity, P>(person)));
        let install: PropertyWatchFactory<S::Entity> = Rc::new(
            move |context: &mut Context, clause_id: u64, target_person| {
                let pred_hook = Rc::clone(&pred);
                let hook_id = context
                    .get_property_value_store_mut::<S::Entity, P>()
                    .add_change_hook(Rc::new(move |ctx, person, previous, current| {
                        if target_person.is_some_and(|target| target != person) {
                            return;
                        }
                        let was = pred_hook(previous);
                        let now = pred_hook(current);
                        if was == now {
                            return;
                        }
                        super::settings::on_itinerary_property_clause_changed::<S>(
                            ctx, person, clause_id, was,
                        );
                    }));
                Box::new(move |ctx: &mut Context| {
                    ctx.get_property_value_store_mut::<S::Entity, P>()
                        .remove_change_hook(hook_id);
                })
            },
        );
        self.property_clauses
            .push(PropertyClauseSpec { eval, install });
        self
    }

    /// Assign this modifier to a [`ModifierGroup`] declared with
    /// [`define_modifier_group!`](crate::define_modifier_group) using
    /// [`Combine::HighestPriority`], so overlapping active entries in the same
    /// group resolve by highest `.priority(...)` instead of stacking.
    ///
    /// # Panics
    ///
    /// If `group` does not use [`Combine::HighestPriority`].
    #[must_use]
    pub fn group<G: ModifierGroup>(mut self, group: G) -> Self {
        assert!(
            matches!(group.combine(), Combine::HighestPriority),
            "itinerary modifier groups must use Combine::HighestPriority"
        );
        self.group = Some(group.key());
        self
    }

    /// Execution priority (default `0`). Active modifiers run in ascending
    /// priority order so higher-priority modifiers run last and override
    /// lower-priority ones; within a `.group(...)`, only entries with the
    /// highest priority run.
    #[must_use]
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.group.is_none()
    }
}

pub(super) struct InstalledPropertyClause<E: Entity> {
    pub(super) id: u64,
    pub(super) eval: PersonPredicate<E>,
    pub(super) unsubscribe: UnsubscribeFn,
}

pub(super) struct ItineraryModifierEntry<S: SettingKind> {
    pub(super) key: ModifierKey,
    pub(super) generation: u32,
    pub(super) steps: SmallVec<[ItineraryOp<S>; 2]>,
    pub(super) active: (Bound<f64>, Bound<f64>),
    pub(super) condition: Option<PersonPredicate<S::Entity>>,
    pub(super) property_clauses: SmallVec<[InstalledPropertyClause<S::Entity>; 1]>,
    pub(super) group: Option<ModifierGroupKey>,
    pub(super) priority: i32,
}

/// Earliest time `t` at which `bound` changes activity status.
pub(super) fn bound_transition_time(bound: Bound<f64>, is_start: bool) -> Option<f64> {
    match (bound, is_start) {
        (Bound::Included(t), true) | (Bound::Excluded(t), false) => Some(t),
        (Bound::Excluded(t), true) | (Bound::Included(t), false) => Some(t.next_up()),
        (Bound::Unbounded, _) => None,
    }
}

impl<S: SettingKind> ItineraryModifierEntry<S> {
    pub(super) fn from_modifier(
        context: &mut Context,
        key: ModifierKey,
        generation: u32,
        now: f64,
        target_person: Option<EntityId<S::Entity>>,
        next_clause_id: &mut u64,
        modifier: ItineraryModifier<S>,
    ) -> Option<Self> {
        let already_ended = match modifier.active.1 {
            Bound::Included(end) => now > end,
            Bound::Excluded(end) => now >= end,
            Bound::Unbounded => false,
        };
        if modifier.is_empty() || already_ended {
            return None;
        }
        let mut property_clauses = SmallVec::new();
        for spec in modifier.property_clauses {
            let clause_id = *next_clause_id;
            *next_clause_id = next_clause_id.wrapping_add(1);
            let unsubscribe = (spec.install)(context, clause_id, target_person);
            property_clauses.push(InstalledPropertyClause {
                id: clause_id,
                eval: spec.eval,
                unsubscribe,
            });
        }
        Some(Self {
            key,
            generation,
            steps: modifier.steps,
            active: modifier.active,
            condition: modifier.condition,
            property_clauses,
            group: modifier.group,
            priority: modifier.priority,
        })
    }

    pub(super) fn drain_unsubscribes(self, out: &mut Vec<UnsubscribeFn>) {
        for clause in self.property_clauses {
            out.push(clause.unsubscribe);
        }
    }

    pub(super) fn transition_times(&self) -> [Option<f64>; 2] {
        [
            bound_transition_time(self.active.0, true),
            bound_transition_time(self.active.1, false),
        ]
    }

    pub(super) fn next_transition_after(&self, now: f64) -> Option<f64> {
        self.transition_times()
            .into_iter()
            .flatten()
            .filter(|&t| t > now)
            .reduce(f64::min)
    }

    pub(super) fn matches(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        time: f64,
        clause_override: Option<(u64, bool)>,
    ) -> bool {
        if !self.active.contains(&time) {
            return false;
        }
        if let Some(cond) = &self.condition {
            if !cond(context, person) {
                return false;
            }
        }
        for clause in &self.property_clauses {
            let matched = match clause_override {
                Some((id, value)) if id == clause.id => value,
                _ => (clause.eval)(context, person),
            };
            if !matched {
                return false;
            }
        }
        true
    }

    pub(super) fn apply(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        current: Option<Itinerary<S>>,
    ) -> Option<Itinerary<S>> {
        let mut value = current;
        for step in &self.steps {
            value = step.apply(context, person, value);
        }
        value
    }
}

/// Apply all matching policies and per-person itinerary modifiers to `base` in
/// deterministic order (resolving `.group(...)` by highest priority, then
/// running survivors in ascending `(priority, is_personal, generation)` order).
pub(super) fn apply_itinerary_modifiers<S: SettingKind>(
    context: &Context,
    person: EntityId<S::Entity>,
    time: f64,
    base: Option<Itinerary<S>>,
    policies: &[ItineraryModifierEntry<S>],
    personal: &[ItineraryModifierEntry<S>],
    clause_override: Option<(u64, bool)>,
) -> Option<Itinerary<S>> {
    struct Matched<'a, S: SettingKind> {
        entry: &'a ItineraryModifierEntry<S>,
        is_personal: bool,
    }

    let mut matched: SmallVec<[Matched<'_, S>; 4]> = SmallVec::new();
    let mut any_grouped = false;
    for entry in policies {
        if entry.matches(context, person, time, clause_override) {
            any_grouped |= entry.group.is_some();
            matched.push(Matched {
                entry,
                is_personal: false,
            });
        }
    }
    for entry in personal {
        if entry.matches(context, person, time, clause_override) {
            any_grouped |= entry.group.is_some();
            matched.push(Matched {
                entry,
                is_personal: true,
            });
        }
    }
    if matched.is_empty() {
        return base;
    }

    if any_grouped {
        let mut group_max: SmallVec<[(ModifierGroupKey, i32); 4]> = SmallVec::new();
        for item in &matched {
            if let Some(group_key) = item.entry.group {
                if let Some((_, best)) = group_max.iter_mut().find(|(key, _)| *key == group_key) {
                    if item.entry.priority > *best {
                        *best = item.entry.priority;
                    }
                } else {
                    group_max.push((group_key, item.entry.priority));
                }
            }
        }
        matched.retain(|item| match item.entry.group {
            None => true,
            Some(group_key) => group_max
                .iter()
                .find(|(key, _)| *key == group_key)
                .is_some_and(|&(_, best)| item.entry.priority == best),
        });
    }

    if matched.len() > 1 {
        matched.sort_unstable_by_key(|item| {
            (item.entry.priority, item.is_personal, item.entry.generation)
        });
    }

    let mut current = base;
    for item in matched {
        current = item.entry.apply(context, person, current);
    }
    current
}
