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
use crate::core_epi::transmission_modifier::{ActiveWindow, ClockTimeRange};
use crate::entity::property::Property;
use crate::entity::property_value_store_core::PropertyChangeHook;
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
type PropertyWatchFactory<E> = Rc<dyn Fn(&mut Context, Option<EntityId<E>>) -> UnsubscribeFn>;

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
    pub(super) active: ActiveWindow,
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
            active: ActiveWindow::UNBOUNDED,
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

    /// Limit this modifier to times in `times`, accepting simulation days
    /// (`.clock_time(10.0..60.0)`) or calendar [`Date`](crate::calendar::Date),
    /// [`Week`](crate::calendar::Week), or [`Day`](crate::calendar::Day) ranges
    /// (`.clock_time(mar_15..=jun_01)`). Does not schedule plans or keep the
    /// simulation running.
    #[must_use]
    pub fn clock_time(mut self, times: impl ClockTimeRange) -> Self {
        self.active = ActiveWindow::from_range(times);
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
        let eval: PersonPredicate<S::Entity> =
            Rc::new(move |ctx, person| predicate(ctx.get_property::<S::Entity, P>(person)));
        let install: PropertyWatchFactory<S::Entity> =
            Rc::new(move |context: &mut Context, target_person| {
                let hook_id = context
                    .get_property_value_store_mut::<S::Entity, P>()
                    .add_change_hook(PropertyChangeHook {
                        before: Rc::new(move |ctx, person| {
                            if target_person.is_some_and(|target| target != person) {
                                return;
                            }
                            super::settings::before_itinerary_property_change::<S>(ctx, person);
                        }),
                        after: Rc::new(move |ctx, person| {
                            if target_person.is_some_and(|target| target != person) {
                                return;
                            }
                            super::settings::after_itinerary_property_change::<S>(ctx, person);
                        }),
                    });
                Box::new(move |ctx: &mut Context| {
                    ctx.get_property_value_store_mut::<S::Entity, P>()
                        .remove_change_hook(hook_id);
                })
            });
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
        modifier: ItineraryModifier<S>,
    ) -> Option<Self> {
        let active = modifier.active.resolve(context);
        let already_ended = match active.1 {
            Bound::Included(end) => now > end,
            Bound::Excluded(end) => now >= end,
            Bound::Unbounded => false,
        };
        if modifier.is_empty() || already_ended {
            return None;
        }
        let mut property_clauses = SmallVec::new();
        for spec in modifier.property_clauses {
            let unsubscribe = (spec.install)(context, target_person);
            property_clauses.push(InstalledPropertyClause {
                eval: spec.eval,
                unsubscribe,
            });
        }
        Some(Self {
            key,
            generation,
            steps: modifier.steps,
            active,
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
            if !(clause.eval)(context, person) {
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
) -> Option<Itinerary<S>> {
    struct Matched<'a, S: SettingKind> {
        entry: &'a ItineraryModifierEntry<S>,
        is_personal: bool,
    }

    let mut matched: SmallVec<[Matched<'_, S>; 4]> = SmallVec::new();
    let mut any_grouped = false;
    for entry in policies {
        if entry.matches(context, person, time) {
            any_grouped |= entry.group.is_some();
            matched.push(Matched {
                entry,
                is_personal: false,
            });
        }
    }
    for entry in personal {
        if entry.matches(context, person, time) {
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

#[cfg(test)]
mod tests {
    use super::ItineraryModifier;
    use crate::core_epi::settings::test_support::*;
    use crate::core_epi::settings::{Itinerary, ItineraryAssignment, SettingsExt};
    use crate::prelude::*;
    use crate::{define_modifier, define_settings};

    #[test]
    fn personal_itinerary_modifier_overrides_the_assignment() {
        let (mut context, people) = context_with(3);
        let home = home_for_all(&mut context, &people);
        let community = context.create_population_setting_group(COMMUNITY, ());
        assert_eq!(context.sample_setting::<Setting>(people[0]), None);
        // The bound does not wait for an itinerary.
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);

        context.set_itinerary_assignment(Itinerary::new([(COMMUNITY, 1.0)]));
        context.set_itinerary_modifier(
            people[1],
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([(HOME, 1.0)])),
        );
        assert_eq!(
            context.sample_setting(people[0]),
            Some((COMMUNITY, community))
        );
        assert_eq!(context.sample_setting(people[1]), Some((HOME, home)));
        // Both are members at home, so both bounds allow for it.
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    fn itinerary_modifier_zeroes_excluded_shares_without_mutating_membership() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        let handle = context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        // Membership stays intact, while effective presence and sampling exclude people[0] at work.
        assert_eq!(context.setting_group(people[0], WORK), Some(work));
        assert_eq!(context.setting_group(people[0], HOME), Some(home));
        assert_eq!(context.setting_group_size(work), 3);
        assert_eq!(context.setting_group_participants(work), 2);
        assert_eq!(context.setting_member_share(people[0], work), 0.0);
        assert_eq!(context.setting_member_multiplier(people[0], work), 0.0);
        for _ in 0..20 {
            assert_eq!(
                context.sample_setting_contact(people[1], work),
                Some(people[2])
            );
        }

        // Replacing the same kind updates it; stale handle leaves the replacement untouched.
        context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([WORK]),
        );
        context.clear_itinerary_modifier::<Setting>(handle);
        assert_eq!(context.setting_member_share(people[0], work), 1.0);
        assert_eq!(context.setting_member_share(people[0], home), 0.0);

        context.remove_itinerary_modifier::<Setting>(people[0], HomeIsolation);
        assert_eq!(context.setting_group_participants(work), 3);
        assert!((context.setting_member_share(people[0], home) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn bound_holds_across_itinerary_modifiers_and_removal() {
        // Alone at home (multiplier 0), with two others at work (multiplier 2).
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people[..1]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        // Isolated at home: a bound from the current itinerary alone would be
        // 0, ending the transmission loop before isolation does.
        let handle = context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        let bound = context.max_setting_multiplier::<Setting>(people[0]);
        assert_eq!(bound, 2.0);

        context.clear_itinerary_modifier::<Setting>(handle);
        for _ in 0..50 {
            let (_setting, group) = context.sample_setting::<Setting>(people[0]).unwrap();
            assert!(context.setting_member_multiplier(people[0], group) <= bound);
        }
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), bound);
    }

    #[test]
    fn composable_itinerary_modifiers_stack_by_priority_and_preserve_independent_lifetimes() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let hospital = context.add_setting_kind::<Setting>("Hospital", 0.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        let ward = context.create_setting_group(hospital, ());
        for &p in &people {
            context.add_setting_member(work, p);
            context.add_setting_member(ward, p);
        }
        context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(Itinerary::new([
            (HOME, 0.3),
            (WORK, 0.5),
            (COMMUNITY, 0.2),
        ]));

        // Policy (priority 0): weekend shifts Work 50/50 to Home and Community.
        context.set_itinerary_policy(
            Weekend,
            ItineraryModifier::new().redirect(WORK, [(HOME, 0.5), (COMMUNITY, 0.5)]),
        );
        let p0 = people[0];
        let after_weekend = context.itinerary::<Setting>(p0).unwrap();
        assert!((after_weekend.ratio(HOME) - 0.55).abs() < 1e-12);
        assert_eq!(after_weekend.ratio(WORK), 0.0);
        assert!((after_weekend.ratio(COMMUNITY) - 0.45).abs() < 1e-12);

        // Per-person isolation (priority 10) + quarantine (priority 10) stack independently.
        let iso = context.set_itinerary_modifier(
            p0,
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]).priority(10),
        );
        let quar = context.set_itinerary_modifier(
            p0,
            Quarantine,
            ItineraryModifier::new().restrict([HOME]).priority(10),
        );
        assert_eq!(context.itinerary::<Setting>(p0).unwrap().ratio(HOME), 1.0);

        // Hospitalization (priority 20) overrides isolation and quarantine.
        let hosp = context.set_itinerary_modifier(
            p0,
            Hospitalized,
            ItineraryModifier::new()
                .replace(Itinerary::new([(hospital, 1.0)]))
                .priority(20),
        );
        assert_eq!(
            context.itinerary::<Setting>(p0).unwrap().ratio(hospital),
            1.0
        );
        assert_eq!(context.setting_member_share(p0, ward), 1.0);
        assert_eq!(context.setting_member_share(p0, home), 0.0);

        // Discharge restores HomeIsolation + Quarantine underneath.
        context.clear_itinerary_modifier::<Setting>(hosp);
        assert_eq!(context.itinerary::<Setting>(p0).unwrap().ratio(HOME), 1.0);

        // Clearing isolation leaves quarantine active.
        context.clear_itinerary_modifier::<Setting>(iso);
        assert_eq!(context.itinerary::<Setting>(p0).unwrap().ratio(HOME), 1.0);

        // Clearing quarantine restores the Weekend policy underneath.
        context.clear_itinerary_modifier::<Setting>(quar);
        let restored = context.itinerary::<Setting>(p0).unwrap();
        assert!((restored.ratio(HOME) - 0.55).abs() < 1e-12);
        assert!((restored.ratio(COMMUNITY) - 0.45).abs() < 1e-12);

        // Complete isolation (`clear`) zeroes all shares and returns None.
        let full_iso = context.set_itinerary_modifier(
            p0,
            HomeIsolation,
            ItineraryModifier::<Setting>::new().clear().priority(30),
        );
        assert_eq!(context.itinerary::<Setting>(p0), None);
        assert_eq!(context.setting_member_share(p0, home), 0.0);
        context.clear_itinerary_modifier::<Setting>(full_iso);

        // Clearing the Weekend policy restores the base itinerary.
        context.clear_itinerary_policy::<Setting>(Weekend);
        let base = context.itinerary::<Setting>(p0).unwrap();
        assert!((base.ratio(WORK) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn itinerary_modifier_group_resolves_highest_priority_and_supports_exemptions() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.2), (WORK, 0.8)]));

        let county_resident = people[0];
        let exempted = people[1];
        let state_only = people[2];

        // State WFH: 50% of Work -> Home (priority 1).
        context.set_itinerary_policy(
            StateWfh,
            ItineraryModifier::new()
                .redirect(WORK, [(HOME, 0.5)])
                .group(WfhGroup)
                .priority(1),
        );
        // County WFH: 80% of Work -> Home (priority 2) for county_resident and exempted.
        context.set_itinerary_policy(
            CountyWfh,
            ItineraryModifier::new()
                .redirect(WORK, [(HOME, 0.8)])
                .group(WfhGroup)
                .priority(2)
                .when(move |_, p| p == county_resident || p == exempted),
        );
        // Exemption: priority 3 no-op in WfhGroup cancels lower-priority WFH rules for `exempted`.
        context.set_itinerary_modifier(
            exempted,
            WfhExemption,
            ItineraryModifier::<Setting>::new()
                .group(WfhGroup)
                .priority(3),
        );

        // State-only: 50% of 0.8 = 0.4 left at Work.
        assert!(
            (context
                .itinerary::<Setting>(state_only)
                .unwrap()
                .ratio(WORK)
                - 0.4)
                .abs()
                < 1e-12
        );
        // County resident: 20% of 0.8 = 0.16 left at Work (not stacked to 0.08!).
        assert!(
            (context
                .itinerary::<Setting>(county_resident)
                .unwrap()
                .ratio(WORK)
                - 0.16)
                .abs()
                < 1e-12
        );
        // Exempted worker: full 0.8 at Work.
        assert!((context.itinerary::<Setting>(exempted).unwrap().ratio(WORK) - 0.8).abs() < 1e-12);
    }

    #[test]
    #[should_panic(expected = "Combine::HighestPriority")]
    fn itinerary_modifier_group_rejects_non_priority_combine_rules() {
        let _ = ItineraryModifier::<Setting>::new().group(MinGroup);
    }

    #[test]
    fn clock_time_itinerary_modifiers_sync_participation_lazily_without_scheduling_plans() {
        let (mut context, people) = context_with_work_alpha(20, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(Itinerary::new([
            (HOME, 0.2),
            (WORK, 0.5),
            (COMMUNITY, 0.3),
        ]));

        // Windowed per-person isolation (5.0..10.0) and windowed policy (15.0..20.0).
        context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new()
                .restrict([HOME])
                .clock_time(5.0..10.0),
        );
        context.set_itinerary_policy(
            Weekend,
            ItineraryModifier::new()
                .redirect(WORK, [(HOME, 1.0)])
                .clock_time(15.0..20.0),
        );

        // Without any plans, execute() finishes immediately at t = 0.0 (windows do not keep sim alive).
        context.execute();
        assert_eq!(context.get_current_time(), 0.0);

        // Prime caches at t = 0.0 (neither window active).
        let base_home = context.setting_group_effective_size(home);
        let base_work = context.setting_group_effective_size(work);
        let base_comm = context.setting_group_effective_size(community);
        assert!((base_home - 0.4).abs() < 1e-12);
        assert_eq!(context.setting_group_participants(work), 20);

        let p0 = people[0];
        context.add_plan(6.0, move |ctx| {
            // Per-person isolation window is active: p0 is 100% at Home, 0% at Work/Community.
            assert_eq!(ctx.setting_member_share(p0, home), 1.0);
            assert_eq!(ctx.setting_member_share(p0, work), 0.0);
            assert!((ctx.setting_group_effective_size(home) - 1.2).abs() < 1e-12);
            assert!((ctx.setting_group_effective_size(work) - (base_work - 0.5)).abs() < 1e-12);
            assert!(
                (ctx.setting_group_effective_size(community) - (base_comm - 0.3)).abs() < 1e-12
            );
            assert_eq!(ctx.setting_group_participants(work), 19);
        });
        context.add_plan(11.0, move |ctx| {
            // Per-person isolation window ended: all caches return to base.
            assert!((ctx.setting_group_effective_size(home) - base_home).abs() < 1e-12);
            assert!((ctx.setting_group_effective_size(work) - base_work).abs() < 1e-12);
            assert!((ctx.setting_group_effective_size(community) - base_comm).abs() < 1e-12);
            assert_eq!(ctx.setting_group_participants(work), 20);
        });
        context.add_plan(16.0, move |ctx| {
            // Policy window active: everyone's Work share moved to Home (so p0, p1 have 0.7 Home;
            // p2..p20 have no Home group so their 0.3 Community renormalizes to 1.0).
            assert_eq!(ctx.setting_group_participants(work), 0);
            assert_eq!(ctx.setting_group_effective_size(work), 0.0);
            assert!((ctx.setting_group_effective_size(home) - 1.4).abs() < 1e-12);
        });
        context.add_plan(21.0, move |ctx| {
            // Policy window ended: all caches return to base.
            assert!((ctx.setting_group_effective_size(home) - base_home).abs() < 1e-12);
            assert!((ctx.setting_group_effective_size(work) - base_work).abs() < 1e-12);
            assert!((ctx.setting_group_effective_size(community) - base_comm).abs() < 1e-12);
            assert_eq!(ctx.setting_group_participants(work), 20);
        });
        context.execute();
    }

    #[test]
    fn when_property_itinerary_policy_syncs_caches_and_unsubscribes_on_clear() {
        let (mut context, people) = context_with_work_alpha(20, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.4), (WORK, 0.6)]));

        let policy_handle = context.set_itinerary_policy(
            ChildStayHome,
            ItineraryModifier::new()
                .exclude([WORK])
                .when_property(|is_child: IsChild| is_child.0),
        );

        // Prime caches while everyone is Adult.
        let base_home = context.setting_group_effective_size(home);
        let base_work = context.setting_group_effective_size(work);
        assert!((base_home - 0.8).abs() < 1e-12);
        assert_eq!(context.setting_group_participants(work), 20);

        // Flipping AgeGroup -> Child updates derived IsChild and syncs both caches immediately.
        context.set_property(people[0], AgeGroup::Child);
        assert!((context.setting_group_effective_size(home) - 1.4).abs() < 1e-12);
        assert!((context.setting_group_effective_size(work) - (base_work - 0.6)).abs() < 1e-12);
        assert_eq!(context.setting_group_participants(work), 19);

        // Clearing policy restores shares and unsubscribes the hook cleanly.
        context.clear_itinerary_policy::<Setting>(policy_handle);
        assert!((context.setting_group_effective_size(home) - base_home).abs() < 1e-12);
        assert!((context.setting_group_effective_size(work) - base_work).abs() < 1e-12);
        context.set_property(people[0], AgeGroup::Adult);
        assert!((context.setting_group_effective_size(home) - base_home).abs() < 1e-12);
    }

    #[test]
    fn scale_transform_and_setting_group_data_mut_work() {
        define_settings!(DataSetting for Person { Home, Work }, data = usize);
        let mut context = Context::new();
        context.set_setting_alpha(DataSetting::Home, 1.0);
        context.set_setting_alpha(DataSetting::Work, 1.0);
        let home = context.create_setting_group(DataSetting::Home, 0);
        *context.setting_group_data_mut(home) += 5;
        assert_eq!(*context.setting_group_data(home), 5);

        let person = context.add_entity(Person).unwrap();
        context.set_itinerary_assignment(Itinerary::new([
            (DataSetting::Home, 0.5),
            (DataSetting::Work, 0.5),
        ]));
        context.set_itinerary_modifier(
            person,
            CustomItinerary,
            ItineraryModifier::new().scale(DataSetting::Work, 3.0),
        );
        let scaled = context.itinerary::<DataSetting>(person).unwrap();
        assert!((scaled.ratio(DataSetting::Home) - 0.25).abs() < 1e-12);
        assert!((scaled.ratio(DataSetting::Work) - 0.75).abs() < 1e-12);
    }

    #[test]
    #[should_panic(expected = "different setting type")]
    fn itinerary_modifier_handle_cannot_clear_another_setting_type() {
        define_settings!(OtherSetting for Person { Room });
        let (mut context, people) = context_with(1);
        context.set_setting_alpha(OtherSetting::Room, 1.0);
        let handle = context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        context.clear_itinerary_modifier::<OtherSetting>(handle);
    }

    #[test]
    fn clear_all_itinerary_modifiers_wipes_only_target_kind_across_people() {
        let (mut context, people) = context_with(2);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        let work = context.create_setting_group(WORK, ());
        let home = context.create_setting_group(HOME, ());
        for &person in &people {
            context.add_setting_member(home, person);
            context.add_setting_member(work, person);
        }

        context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        context.set_itinerary_modifier(
            people[1],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        context.set_itinerary_modifier(
            people[1],
            Quarantine,
            ItineraryModifier::new().restrict([HOME]),
        );

        assert!((context.setting_group_effective_size(work) - 0.0).abs() < 1e-12);

        context.clear_all_itinerary_modifiers::<Setting>(HomeIsolation);

        // people[0] returns to Work; people[1] still has Quarantine keeping them at Home.
        assert!((context.setting_member_share(people[0], work) - 0.5).abs() < 1e-12);
        assert!((context.setting_member_share(people[1], work) - 0.0).abs() < 1e-12);
        assert!((context.setting_group_effective_size(work) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn multiple_property_hooks_on_same_property_and_derived_keep_caches_exact() {
        define_property!(
            enum DiseaseState {
                Susceptible,
                Mild,
                Severe,
            },
            Person,
            default_const = DiseaseState::Susceptible
        );
        define_derived_property!(
            struct IsSevere(bool),
            Person,
            [DiseaseState],
            |state| IsSevere(state == DiseaseState::Severe)
        );
        define_modifier!(MildHome);
        define_modifier!(SevereClear);
        define_modifier!(DerivedSevereBoost);

        // Use > 16 members so groups stay on the incremental delta cache path.
        let (mut context, people) = context_with(24);
        let home = context.create_setting_group(HOME, ());
        let work = context.create_setting_group(WORK, ());
        for &person in &people {
            context.add_setting_member(home, person);
            context.add_setting_member(work, person);
        }

        // Combine by_property + two when_property policies on DiseaseState + derived IsSevere.
        context.set_itinerary_assignment(ItineraryAssignment::by_property(
            |state: DiseaseState| match state {
                DiseaseState::Susceptible => Itinerary::new([(HOME, 0.4), (WORK, 0.6)]),
                DiseaseState::Mild => Itinerary::new([(HOME, 0.8), (WORK, 0.2)]),
                DiseaseState::Severe => Itinerary::new([(HOME, 0.5), (WORK, 0.5)]),
            },
        ));
        context.set_itinerary_policy(
            MildHome,
            ItineraryModifier::new()
                .restrict([HOME])
                .when_property(|state: DiseaseState| state == DiseaseState::Mild)
                .priority(5),
        );
        context.set_itinerary_policy(
            SevereClear,
            ItineraryModifier::<Setting>::new()
                .clear()
                .when_property(|state: DiseaseState| state == DiseaseState::Severe)
                .priority(10),
        );
        context.set_itinerary_policy(
            DerivedSevereBoost,
            ItineraryModifier::<Setting>::new()
                .clear()
                .when_property(|severe: IsSevere| severe.0)
                .priority(15),
        );

        let assert_exact = |ctx: &Context| {
            for group in [home, work] {
                let expected_total: f64 = people
                    .iter()
                    .map(|&p| ctx.setting_member_share(p, group))
                    .sum();
                let expected_participants = people
                    .iter()
                    .filter(|&&p| ctx.setting_member_share(p, group) > 0.0)
                    .count();
                assert!(
                    (ctx.setting_group_effective_size(group) - expected_total).abs() < 1e-10,
                    "effective size mismatch: got {}, expected {}",
                    ctx.setting_group_effective_size(group),
                    expected_total
                );
                assert_eq!(ctx.setting_group_participants(group), expected_participants);
            }
        };

        // Prime caches.
        assert_exact(&context);

        // Transition Mild -> Severe -> Susceptible -> Mild across several people.
        for &person in &people[..6] {
            context.set_property(person, DiseaseState::Mild);
            assert_exact(&context);
            context.set_property(person, DiseaseState::Severe);
            assert_exact(&context);
            // Setting the same value again must not corrupt caches or leak a pending snapshot.
            context.set_property(person, DiseaseState::Severe);
            assert_exact(&context);
            context.set_property(person, DiseaseState::Susceptible);
            assert_exact(&context);
        }

        // Re-entrant set_property inside a PropertyChangeEvent handler must also stay exact.
        let trigger = people[6];
        let follower = people[7];
        context.subscribe_to_event(
            move |ctx, event: PropertyChangeEvent<Person, DiseaseState>| {
                if event.entity_id == trigger && event.current == DiseaseState::Severe {
                    ctx.set_property(follower, DiseaseState::Mild);
                }
            },
        );
        context.set_property(trigger, DiseaseState::Severe);
        assert_exact(&context);
    }

    #[test]
    fn calendar_date_and_week_clock_time_ranges_sync_itinerary_caches() {
        use crate::calendar::{Date, Week, WeekSystem};

        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let start_date = Date::new(2026, 3, 1).unwrap();
        context.set_start_date(start_date);
        context.set_week_system(WeekSystem::Iso);

        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        // Inclusive Date range: 2026-03-05..=2026-03-06 covers days [4.0, 6.0).
        let mar_5 = Date::new(2026, 3, 5).unwrap();
        let mar_6 = Date::new(2026, 3, 6).unwrap();
        let p0 = people[0];
        context.set_itinerary_modifier(
            p0,
            HomeIsolation,
            ItineraryModifier::new()
                .restrict([HOME])
                .clock_time(mar_5..=mar_6),
        );

        // Inclusive Week range: 2026-W12 starts Mon 2026-03-16 (day 15) and spans [15.0, 22.0).
        let w12 = Week::new(2026, 12).unwrap();
        context.set_itinerary_policy(
            Weekend,
            ItineraryModifier::new()
                .redirect(WORK, [(HOME, 1.0)])
                .clock_time(w12..=w12),
        );

        // Day 3.5 (Mar 4): before isolation.
        context.add_plan(3.5, move |ctx| {
            assert_eq!(ctx.setting_group_participants(work), 4);
            assert!((ctx.setting_member_share(p0, home) - 0.5).abs() < 1e-12);
        });
        // Day 5.5 (Mar 6 afternoon): still inside inclusive 2026-03-05..=2026-03-06.
        context.add_plan(5.5, move |ctx| {
            assert_eq!(ctx.setting_group_participants(work), 3);
            assert_eq!(ctx.setting_member_share(p0, home), 1.0);
        });
        // Day 6.0 (Mar 7 00:00): isolation ended.
        context.add_plan(6.0, move |ctx| {
            assert_eq!(ctx.setting_group_participants(work), 4);
            assert!((ctx.setting_member_share(p0, home) - 0.5).abs() < 1e-12);
        });
        // Day 21.5 (Sun 2026-03-22 afternoon): still inside inclusive 2026-W12.
        context.add_plan(21.5, move |ctx| {
            assert_eq!(ctx.setting_group_participants(work), 0);
            assert_eq!(ctx.setting_member_share(p0, home), 1.0);
        });
        // Day 22.0 (Mon 2026-03-23 00:00): W12 ended.
        context.add_plan(22.0, move |ctx| {
            assert_eq!(ctx.setting_group_participants(work), 4);
            assert!((ctx.setting_member_share(p0, work) - 0.5).abs() < 1e-12);
        });
        context.execute();
    }

    #[test]
    #[should_panic(expected = "no start date")]
    fn calendar_clock_time_without_start_date_panics() {
        use crate::calendar::Date;

        let (mut context, people) = context_with(1);
        let mar_5 = Date::new(2026, 3, 5).unwrap();
        let mar_6 = Date::new(2026, 3, 6).unwrap();
        context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new()
                .restrict([HOME])
                .clock_time(mar_5..mar_6),
        );
    }
}
