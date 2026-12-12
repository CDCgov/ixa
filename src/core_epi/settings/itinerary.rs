use std::marker::PhantomData;
use std::rc::Rc;

use super::store::{after_itinerary_property_change, before_itinerary_property_change};
use super::{SettingKind, MAX_SETTINGS};
use crate::entity::property::Property;
use crate::entity::property_value_store_core::PropertyChangeHook;
use crate::entity::EntityId;
use crate::{Context, ContextEntitiesExt};

/// How a person's time is split across setting kinds: shares of where their
/// attempts happen, not a scale on how many. Proportions are normalized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Itinerary<S> {
    ratios: [f64; MAX_SETTINGS],
    kind: PhantomData<S>,
}

impl<S: SettingKind> Itinerary<S> {
    /// # Panics
    ///
    /// If a proportion is negative or not finite, or none is positive.
    pub fn new(entries: impl IntoIterator<Item = (S, f64)>) -> Self {
        let mut ratios = [0.0; MAX_SETTINGS];
        for (setting, proportion) in entries {
            assert!(
                proportion.is_finite() && proportion >= 0.0,
                "proportion for setting {setting:?} must be finite and non-negative, got {proportion}"
            );
            ratios[setting.index()] += proportion;
        }
        let total: f64 = ratios.iter().sum();
        assert!(
            total > 0.0,
            "itinerary needs at least one positive proportion"
        );
        assert!(
            total.is_finite(),
            "itinerary proportions sum to a non-finite total: {total}"
        );
        for ratio in &mut ratios {
            *ratio /= total;
        }
        Self {
            ratios,
            kind: PhantomData,
        }
    }

    /// The normalized proportion of time in `setting`.
    pub fn ratio(&self, setting: S) -> f64 {
        self.ratios[setting.index()]
    }

    /// The kinds with a positive proportion, each with its normalized
    /// proportion.
    pub fn entries(&self) -> impl Iterator<Item = (S, f64)> + '_ {
        self.ratios
            .iter()
            .enumerate()
            .filter(|&(_, &ratio)| ratio > 0.0)
            .map(|(index, &ratio)| (S::from_index(index), ratio))
    }

    /// Redirect shares of `from` to `targets`, returning the updated itinerary.
    /// Each `(target, fraction)` moves `ratio(from) * fraction` from `from` to
    /// `target`; target fractions must be non-negative and sum to at most 1.0.
    ///
    /// # Panics
    ///
    /// If any target fraction is negative or not finite, or their sum exceeds 1.0.
    #[must_use]
    pub fn redirect(mut self, from: S, targets: impl IntoIterator<Item = (S, f64)>) -> Self {
        let source = self.ratios[from.index()];
        let mut total_fraction = 0.0;
        let mut additions = [0.0; MAX_SETTINGS];
        for (target, fraction) in targets {
            assert!(
                fraction.is_finite() && fraction >= 0.0,
                "redirect fraction for {target:?} must be finite and non-negative, got {fraction}"
            );
            total_fraction += fraction;
            additions[target.index()] += fraction;
        }
        assert!(
            total_fraction <= 1.0 + 1e-12,
            "redirect fractions from {from:?} sum to {total_fraction} (> 1.0)"
        );
        if source > 0.0 && total_fraction > 0.0 {
            let clamped = total_fraction.min(1.0);
            self.ratios[from.index()] = (source * (1.0 - clamped)).max(0.0);
            for (index, &fraction) in additions.iter().enumerate() {
                if fraction > 0.0 {
                    self.ratios[index] += source * fraction;
                }
            }
            let sum: f64 = self.ratios.iter().sum();
            if sum > 0.0 {
                for ratio in &mut self.ratios {
                    *ratio /= sum;
                }
            }
        }
        self
    }

    /// Keep only setting kinds where `keep(setting)` returns `true`,
    /// renormalizing their proportions to sum to 1.0. Returns `None` if no
    /// positive proportion matches.
    #[must_use]
    pub fn restrict(mut self, mut keep: impl FnMut(S) -> bool) -> Option<Self> {
        let mut total = 0.0;
        for (index, ratio) in self.ratios.iter_mut().enumerate() {
            if *ratio > 0.0 {
                if keep(S::from_index(index)) {
                    total += *ratio;
                } else {
                    *ratio = 0.0;
                }
            }
        }
        if total <= 0.0 {
            return None;
        }
        for ratio in &mut self.ratios {
            *ratio /= total;
        }
        Some(self)
    }

    /// Scale `setting`'s proportion by `factor` (finite and non-negative) and
    /// renormalize. Returns `None` if all proportions become `0.0`.
    ///
    /// # Panics
    ///
    /// If `factor` is negative or not finite.
    #[must_use]
    pub fn scale(mut self, setting: S, factor: f64) -> Option<Self> {
        assert!(
            factor.is_finite() && factor >= 0.0,
            "scale factor for {setting:?} must be finite and non-negative, got {factor}"
        );
        self.ratios[setting.index()] *= factor;
        let total: f64 = self.ratios.iter().sum();
        if total <= 0.0 {
            return None;
        }
        for ratio in &mut self.ratios {
            *ratio /= total;
        }
        Some(self)
    }
}

type IndividualFn<S> = Box<dyn Fn(&Context, EntityId<<S as SettingKind>::Entity>) -> Itinerary<S>>;
pub(crate) type UnsubscribeFn = Box<dyn FnOnce(&mut Context)>;
type PropertySubscribeFn = Box<dyn FnOnce(&mut Context) -> UnsubscribeFn>;

/// Where people's itineraries come from: one for everyone, one per value of a
/// property, or one computed per person.
pub struct ItineraryAssignment<S: SettingKind> {
    pub(super) assign: Assign<S>,
    pub(super) subscribe: Option<PropertySubscribeFn>,
}

pub(super) enum Assign<S: SettingKind> {
    Global(Itinerary<S>),
    Individual(IndividualFn<S>),
}

impl<S: SettingKind> ItineraryAssignment<S> {
    /// The same itinerary for everyone.
    pub fn global(itinerary: Itinerary<S>) -> Self {
        Self {
            assign: Assign::Global(itinerary),
            subscribe: None,
        }
    }

    /// An itinerary per value of property `P`, from the person's current value.
    /// Synchronously keeps group participation totals up to date whenever `P`
    /// changes (including derived properties).
    pub fn by_property<P, F>(f: F) -> Self
    where
        P: Property<S::Entity>,
        F: Fn(P) -> Itinerary<S> + 'static,
    {
        let subscribe: PropertySubscribeFn = Box::new(move |context: &mut Context| {
            let hook_id = context
                .get_property_value_store_mut::<S::Entity, P>()
                .add_change_hook(PropertyChangeHook {
                    before: Rc::new(|ctx, person| {
                        before_itinerary_property_change::<S>(ctx, person)
                    }),
                    after: Rc::new(|ctx, person| after_itinerary_property_change::<S>(ctx, person)),
                });
            Box::new(move |ctx: &mut Context| {
                ctx.get_property_value_store_mut::<S::Entity, P>()
                    .remove_change_hook(hook_id);
            })
        });
        Self {
            assign: Assign::Individual(Box::new(move |context, person| {
                f(context.get_property(person))
            })),
            subscribe: Some(subscribe),
        }
    }

    /// An itinerary per person. If the closure depends on external state that
    /// changes mid-simulation, call [`SettingsExt::set_itinerary_assignment`](super::SettingsExt::set_itinerary_assignment)
    /// again after changing that state so cached group participation recomputes.
    pub fn individual<F>(f: F) -> Self
    where
        F: Fn(&Context, EntityId<S::Entity>) -> Itinerary<S> + 'static,
    {
        Self {
            assign: Assign::Individual(Box::new(f)),
            subscribe: None,
        }
    }

    pub(super) fn resolve(&self, context: &Context, person: EntityId<S::Entity>) -> Itinerary<S> {
        match &self.assign {
            Assign::Global(itinerary) => *itinerary,
            Assign::Individual(f) => f(context, person),
        }
    }
}

impl<S: SettingKind> From<Itinerary<S>> for ItineraryAssignment<S> {
    fn from(itinerary: Itinerary<S>) -> Self {
        Self::global(itinerary)
    }
}

impl<S, F> From<F> for ItineraryAssignment<S>
where
    S: SettingKind,
    F: Fn(&Context, EntityId<S::Entity>) -> Itinerary<S> + 'static,
{
    fn from(f: F) -> Self {
        Self::individual(f)
    }
}

#[cfg(test)]
mod tests {
    use super::{Itinerary, ItineraryAssignment};
    use crate::core_epi::settings::test_support::*;
    use crate::core_epi::settings::SettingsExt;
    use crate::core_epi::ItineraryModifier;
    use crate::prelude::*;

    #[test]
    fn itinerary_renormalizes_over_the_kinds_a_person_has() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        // p0, p1 split 0.5/0.5 (home P = 1.0, work P = 2.0); p2 has no home (work share 1.0).
        // p0: 0.5 * (1.0 - 0.5) + 0.5 * (2.0 - 0.5) = 0.25 + 0.75 = 1.0.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );
        // p2: 1.0 * (2.0 - 1.0) = 1.0.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[2]),
            1.0
        );
        // Removed from work: p0 is 100% at home (P = 1.5, M = 0.5), while bound keeps work.
        context.set_setting_member_active(work, people[0], false);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            0.5
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        for _ in 0..20 {
            assert_eq!(
                context.sample_setting::<Setting>(people[0]),
                Some((HOME, home))
            );
        }
    }

    #[test]
    fn itinerary_normalizes() {
        let itinerary = Itinerary::new([(HOME, 2.0), (COMMUNITY, 6.0)]);
        assert_eq!(itinerary.ratio(HOME), 0.25);
        assert_eq!(itinerary.ratio(WORK), 0.0);
        assert_eq!(itinerary.ratio(COMMUNITY), 0.75);
    }

    #[test]
    fn itinerary_assigned_by_property_follows_the_current_value() {
        let (mut context, people) = context_with(2);
        let home = home_for_all(&mut context, &people);
        let community = context.create_population_setting_group(COMMUNITY, ());
        let child = Itinerary::new([(HOME, 1.0)]);
        let adult = Itinerary::new([(COMMUNITY, 1.0)]);
        context.set_itinerary_assignment(ItineraryAssignment::by_property(move |age: AgeGroup| {
            match age {
                AgeGroup::Child => child,
                AgeGroup::Adult => adult,
            }
        }));
        context.set_property(people[0], AgeGroup::Child);
        assert_eq!(context.sample_setting(people[0]), Some((HOME, home)));
        assert_eq!(
            context.sample_setting(people[1]),
            Some((COMMUNITY, community))
        );
        context.set_property(people[0], AgeGroup::Adult);
        assert_eq!(
            context.sample_setting(people[0]),
            Some((COMMUNITY, community))
        );
    }

    #[test]
    fn itinerary_assigned_individually_by_closure() {
        let (mut context, people) = context_with(2);
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(|_: &Context, _| Itinerary::new([(COMMUNITY, 1.0)]));
        assert_eq!(
            context.sample_setting(people[1]),
            Some((COMMUNITY, community))
        );
    }

    #[test]
    fn itinerary_redirect_shifts_share_and_preserves_unit_sum() {
        let base = Itinerary::new([(HOME, 0.3), (WORK, 0.5), (COMMUNITY, 0.2)]);
        let weekend = base.redirect(WORK, [(HOME, 0.5), (COMMUNITY, 0.5)]);
        assert!((weekend.ratio(HOME) - 0.55).abs() < 1e-12);
        assert_eq!(weekend.ratio(WORK), 0.0);
        assert!((weekend.ratio(COMMUNITY) - 0.45).abs() < 1e-12);

        // Redirecting a zero-share kind is a no-op.
        let unchanged = weekend.redirect(WORK, [(HOME, 1.0)]);
        assert_eq!(unchanged, weekend);

        // Partial redirect keeps the remainder on `from`.
        let hybrid = base.redirect(WORK, [(HOME, 0.4)]);
        assert!((hybrid.ratio(HOME) - 0.5).abs() < 1e-12);
        assert!((hybrid.ratio(WORK) - 0.3).abs() < 1e-12);
        assert!((hybrid.ratio(COMMUNITY) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn by_property_updates_participation_synchronously_and_survives_override() {
        // Test across a small list group (home), a large list group (work, > 16),
        // and a population group (community) to exercise all delta paths.
        let (mut context, people) = context_with_work_alpha(25, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());

        let adult = Itinerary::new([(HOME, 0.2), (WORK, 0.5), (COMMUNITY, 0.3)]);
        let child = Itinerary::new([(HOME, 0.7), (WORK, 0.1), (COMMUNITY, 0.2)]);
        context.set_itinerary_assignment(ItineraryAssignment::by_property(move |age: AgeGroup| {
            match age {
                AgeGroup::Adult => adult,
                AgeGroup::Child => child,
            }
        }));

        // Prime all caches.
        let initial_work = group_effective_size(&context, work);
        let initial_comm = group_effective_size(&context, community);
        assert!((group_effective_size(&context, home) - 0.4).abs() < 1e-12);

        // Changing AgeGroup updates every group synchronously (no execute() needed).
        context.set_property(people[0], AgeGroup::Child);
        assert!((group_effective_size(&context, home) - 0.9).abs() < 1e-12);
        assert!((group_effective_size(&context, work) - (initial_work - 0.4)).abs() < 1e-12);
        assert!((group_effective_size(&context, community) - (initial_comm - 0.1)).abs() < 1e-12);

        // Immediately setting an itinerary modifier right after set_property must apply the exact
        // delta from Child's shares, not corrupt totals with a stale deferred event.
        let iso = context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        assert!((group_effective_size(&context, home) - 1.2).abs() < 1e-12);
        assert!((group_effective_size(&context, work) - (initial_work - 0.5)).abs() < 1e-12);
        assert!((group_effective_size(&context, community) - (initial_comm - 0.3)).abs() < 1e-12);

        // Clearing the modifier restores Child's shares cleanly.
        context.clear_itinerary_modifier::<Setting>(iso);
        assert!((group_effective_size(&context, home) - 0.9).abs() < 1e-12);
        assert!((group_effective_size(&context, work) - (initial_work - 0.4)).abs() < 1e-12);
        assert!((group_effective_size(&context, community) - (initial_comm - 0.1)).abs() < 1e-12);

        // Switching away from by_property cleanly unsubscribes the old hook.
        context.set_itinerary_assignment(Itinerary::new([(WORK, 1.0)]));
        assert!((group_effective_size(&context, work) - 25.0).abs() < 1e-12);
        context.set_property(people[0], AgeGroup::Adult);
        assert!((group_effective_size(&context, work) - 25.0).abs() < 1e-12);
    }

    #[test]
    fn itinerary_restrict_normalizes_and_handles_empty() {
        let base = Itinerary::new([(HOME, 0.25), (WORK, 0.25), (COMMUNITY, 0.5)]);

        // Restricting to Home + Work normalizes 0.25:0.25 -> 0.5:0.5.
        let filtered = base.restrict(|setting| setting != COMMUNITY).unwrap();
        assert!((filtered.ratio(HOME) - 0.5).abs() < 1e-12);
        assert!((filtered.ratio(WORK) - 0.5).abs() < 1e-12);
        assert_eq!(filtered.ratio(COMMUNITY), 0.0);

        // Redirecting Community after restricting leaves Home/Work unchanged.
        let redirected = filtered.redirect(COMMUNITY, [(HOME, 1.0)]);
        assert!((redirected.ratio(HOME) - 0.5).abs() < 1e-12);
        assert!((redirected.ratio(WORK) - 0.5).abs() < 1e-12);

        // Restricting to no matching entries returns None.
        assert_eq!(base.restrict(|_| false), None);
    }
}
