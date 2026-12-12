use smallvec::SmallVec;

use super::ext::SettingsExt;
use super::store::{SettingsStore, NO_GROUP};
use super::{CoreEpiSettingsRng, SettingGroupId, SettingKind, MAX_SETTINGS};
use crate::entity::EntityId;
use crate::rand::{Rng, RngExt};
use crate::random::sample_single_excluding;
use crate::{Context, ContextEntitiesExt};

impl<S: SettingKind> SettingsStore<S> {
    pub(super) fn sample_contact_in_group<R: Rng>(
        &self,
        context: &Context,
        rng: &mut R,
        person: EntityId<S::Entity>,
        setting: S,
        group: u32,
    ) -> Option<EntityId<S::Entity>> {
        let record = self.group(group);
        if !record.active {
            return None;
        }
        let participation = self.group_participation(context, setting, group);
        let my_share = self.person_share_in_group(context, person, setting, group);
        if participation.participants == 0
            || (my_share > 0.0 && participation.participants <= 1)
            || participation.total <= 0.0
        {
            return None;
        }
        let other_total = participation.total - my_share;
        if other_total <= 1e-12 {
            return None;
        }
        let is_population = self.is_population_group(setting, group);
        let active_size = if is_population {
            self.population_group_size(setting, context.get_entity_count::<S::Entity>())
        } else {
            record.members.len()
        };
        if active_size == 0 || (my_share > 0.0 && active_size <= 1) {
            return None;
        }
        // Fast path 1: all active members share the exact same participation weight.
        if participation.uniform && participation.participants as usize == active_size {
            return if is_population {
                for _ in 0..64 {
                    let contact = context
                        .query(S::Entity::default())
                        .sample_entity_excluding(rng, person)?;
                    if self.member(contact, setting).group == NO_GROUP {
                        return Some(contact);
                    }
                }
                self.sample_population_contact_weighted_scan(context, rng, person, setting, group)
            } else {
                sample_single_excluding(rng, &record.members, person.0 as u32)
                    .map(|&member_idx| EntityId::new(member_idx as usize))
            };
        }
        // Fast path 2: small list groups use a direct L1-cache weighted scan (zero rejections).
        if !is_population && record.members.len() <= 16 {
            return self.sample_contact_weighted_scan(
                context,
                rng,
                person,
                setting,
                group,
                Some(other_total),
            );
        }
        // Fast path 3: large list groups and population groups use O(1) expected rejection.
        let max_share = participation.max_share;
        if is_population {
            for _ in 0..256 {
                let contact = context
                    .query(S::Entity::default())
                    .sample_entity_excluding(rng, person)?;
                if self.member(contact, setting).group != NO_GROUP {
                    continue;
                }
                let share = self.person_share_in_group(context, contact, setting, group);
                if share > 0.0 && (share >= max_share || rng.random::<f64>() * max_share < share) {
                    return Some(contact);
                }
            }
            // Extreme-skew fallback: exact weighted scan guarantees termination.
            self.sample_population_contact_weighted_scan(context, rng, person, setting, group)
        } else {
            for _ in 0..64 {
                let &candidate_idx =
                    sample_single_excluding(rng, &record.members, person.0 as u32)?;
                let contact = EntityId::new(candidate_idx as usize);
                let share = self.person_share_in_group(context, contact, setting, group);
                if share > 0.0 && (share >= max_share || rng.random::<f64>() * max_share < share) {
                    return Some(contact);
                }
            }
            // Extreme-skew fallback: exact two-pass weighted scan guarantees termination.
            self.sample_contact_weighted_scan(context, rng, person, setting, group, None)
        }
    }

    fn sample_population_contact_weighted_scan<R: Rng>(
        &self,
        context: &Context,
        rng: &mut R,
        person: EntityId<S::Entity>,
        setting: S,
        group: u32,
    ) -> Option<EntityId<S::Entity>> {
        let mut exact_total = 0.0;
        for candidate in context.get_entity_iterator::<S::Entity>() {
            if candidate == person || self.member(candidate, setting).group != NO_GROUP {
                continue;
            }
            exact_total += self.person_share_in_group(context, candidate, setting, group);
        }
        if exact_total <= 0.0 {
            return None;
        }
        let target = rng.random::<f64>() * exact_total;
        let mut acc = 0.0;
        let mut last = None;
        for candidate in context.get_entity_iterator::<S::Entity>() {
            if candidate == person || self.member(candidate, setting).group != NO_GROUP {
                continue;
            }
            let share = self.person_share_in_group(context, candidate, setting, group);
            if share > 0.0 {
                acc += share;
                last = Some(candidate);
                if target < acc {
                    return last;
                }
            }
        }
        last
    }

    fn sample_contact_weighted_scan<R: Rng>(
        &self,
        context: &Context,
        rng: &mut R,
        person: EntityId<S::Entity>,
        setting: S,
        group: u32,
        other_total: Option<f64>,
    ) -> Option<EntityId<S::Entity>> {
        let members = &self.group(group).members;
        let total = match other_total {
            Some(total) => total,
            None => {
                let mut exact = 0.0;
                for &member_idx in members {
                    if member_idx as usize != person.0 {
                        exact += self.person_share_in_group(
                            context,
                            EntityId::new(member_idx as usize),
                            setting,
                            group,
                        );
                    }
                }
                if exact <= 0.0 {
                    return None;
                }
                exact
            }
        };
        let target = rng.random::<f64>() * total;
        let mut acc = 0.0;
        let mut last = None;
        for &member_idx in members {
            if member_idx as usize == person.0 {
                continue;
            }
            let candidate = EntityId::new(member_idx as usize);
            let share = self.person_share_in_group(context, candidate, setting, group);
            if share > 0.0 {
                acc += share;
                last = Some(candidate);
                if target < acc {
                    return last;
                }
            }
        }
        last
    }
}

/// Draw one `(group, weight)` entry in proportion to `weight`.
fn draw_weighted_group(entries: &[(u32, f64)], unit_draw: f64) -> Option<u32> {
    let total: f64 = entries.iter().map(|&(_, weight)| weight).sum();
    if total <= 0.0 {
        return None;
    }
    let mut accumulated = 0.0;
    let mut last = None;
    for &(group, weight) in entries {
        if weight > 0.0 {
            accumulated += weight;
            last = Some(group);
            if unit_draw * total < accumulated {
                return last;
            }
        }
    }
    last
}

/// The kind a uniform draw `unit_draw` in `[0, 1)` lands on, in proportion to
/// `weights`; `None` if all are 0.
fn draw_setting<S: SettingKind>(weights: &[f64; MAX_SETTINGS], unit_draw: f64) -> Option<S> {
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return None;
    }
    let mut accumulated = 0.0;
    let mut last = None;
    for (index, &weight) in weights.iter().enumerate() {
        if weight > 0.0 {
            accumulated += weight;
            last = Some(S::from_index(index));
            if unit_draw * total < accumulated {
                return last;
            }
        }
    }
    last
}

/// Draw a setting, active open group index, and `person`'s normalized share in
/// that group in a single lookup.
pub(super) fn sample_setting_with_share<S: SettingKind, C: SettingsExt>(
    context: &C,
    person: EntityId<S::Entity>,
) -> Option<(S, u32, f64)> {
    let store = S::store(context);
    let itinerary = store.itinerary(context.as_ref(), person)?;
    let single_group =
        store.extra_memberships.is_empty() || store.extra_memberships.get(person).is_none();
    let mut ratios = [0.0; MAX_SETTINGS];
    let mut first_groups = [NO_GROUP; MAX_SETTINGS];
    let mut ratio_sum = 0.0;
    for (setting, ratio) in itinerary.entries() {
        if let Some(group) = store.first_active_group_of(person, setting) {
            let idx = setting.index();
            ratios[idx] = ratio;
            first_groups[idx] = group;
            ratio_sum += ratio;
        }
    }
    if ratio_sum <= 0.0 {
        return None;
    }
    let setting: S = context.sample(CoreEpiSettingsRng, |rng| {
        draw_setting(&ratios, rng.random())
    })?;
    let idx = setting.index();
    let kind_share = ratios[idx] / ratio_sum;
    if single_group {
        return Some((setting, first_groups[idx], kind_share));
    }
    let active = store.active_groups_of(person, setting);
    let (group_idx, within_share) = if active.len() == 1 {
        (active[0].0, 1.0)
    } else {
        let weight_sum: f64 = active.iter().map(|&(_, weight)| weight).sum();
        let drawn = context.sample(CoreEpiSettingsRng, |rng| {
            draw_weighted_group(&active, rng.random())
        })?;
        let weight = active
            .iter()
            .find(|&&(group, _)| group == drawn)
            .map_or(0.0, |&(_, weight)| weight);
        (drawn, weight / weight_sum)
    };
    Some((setting, group_idx, kind_share * within_share))
}

/// Draw a setting, active open group, and `person`'s exact participation-symmetric
/// multiplier `(P_g - pi_{person, g}) * P_g^(alpha - 1)` in a single lookup.
pub(in crate::core_epi) fn sample_setting_and_multiplier<S: SettingKind, C: SettingsExt>(
    context: &C,
    person: EntityId<S::Entity>,
) -> Option<(S, SettingGroupId<S>, f64)> {
    let (setting, group_idx, my_share) = sample_setting_with_share::<S, _>(context, person)?;
    let store = S::store(context);
    let participation = store.group_participation(context.as_ref(), setting, group_idx);
    let multiplier =
        SettingsStore::<S>::member_multiplier_from_participation(participation, my_share);
    Some((setting, SettingGroupId::new(group_idx), multiplier))
}

/// Draw a setting and active open group for `person` weighted by
/// `pi_{person, g} * (P_g - pi_{person, g}) * P_g^(alpha - 1)`. Used by
/// [`TransmissionManager::sample_setting_attempt`](crate::core_epi::TransmissionManager::sample_setting_attempt).
pub(in crate::core_epi) fn sample_setting_by_rate<S: SettingKind, C: SettingsExt>(
    context: &C,
    person: EntityId<S::Entity>,
) -> Option<(S, SettingGroupId<S>)> {
    let store = S::store(context);
    let shares = store.active_shares(context.as_ref(), person);
    if shares.is_empty() {
        return None;
    }
    let weighted_rates: SmallVec<[(u32, f64); 4]> = shares
        .iter()
        .map(|&(group_idx, my_share)| {
            let setting = S::from_index(usize::from(store.group(group_idx).kind));
            let participation = store.group_participation(context.as_ref(), setting, group_idx);
            let multiplier =
                SettingsStore::<S>::member_multiplier_from_participation(participation, my_share);
            (group_idx, my_share * multiplier)
        })
        .collect();
    let group_idx = context.sample(CoreEpiSettingsRng, |rng| {
        draw_weighted_group(&weighted_rates, rng.random())
    })?;
    let setting = S::from_index(usize::from(store.group(group_idx).kind));
    Some((setting, SettingGroupId::new(group_idx)))
}

#[cfg(test)]
mod tests {
    use super::{draw_setting, sample_setting_by_rate};
    use crate::core_epi::settings::test_support::*;
    use crate::core_epi::settings::{Itinerary, SettingKind, SettingsExt, MAX_SETTINGS};
    use crate::core_epi::ItineraryModifier;
    use crate::prelude::*;

    #[test]
    fn population_group_samples_anyone_else() {
        let (mut context, people) = context_with(3);
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(Itinerary::new([(COMMUNITY, 1.0)]));
        for _ in 0..20 {
            let contact = context
                .sample_setting_contact(people[0], community)
                .unwrap();
            assert_ne!(contact, people[0]);
        }
    }

    #[test]
    fn draw_setting_by_weight() {
        let mut weights = [0.0; MAX_SETTINGS];
        assert_eq!(draw_setting::<Setting>(&weights, 0.5), None);
        weights[HOME.index()] = 1.0;
        weights[COMMUNITY.index()] = 3.0;
        assert_eq!(draw_setting::<Setting>(&weights, 0.0), Some(HOME));
        assert_eq!(draw_setting::<Setting>(&weights, 0.2499), Some(HOME));
        assert_eq!(draw_setting::<Setting>(&weights, 0.25), Some(COMMUNITY));
        assert_eq!(draw_setting::<Setting>(&weights, 0.9999), Some(COMMUNITY));
    }

    #[test]
    fn sample_setting_draws_by_ratio_over_kinds_with_a_group() {
        let (mut context, people) = context_with_work_alpha(1, 1.0);
        let home = home_for_all(&mut context, &people);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.1), (WORK, 0.9)]));
        // No workplace, so every attempt is at home, even alone there: the
        // multiplier, not the draw, thins it out.
        for _ in 0..20 {
            assert_eq!(context.sample_setting(people[0]), Some((HOME, home)));
        }
        assert_eq!(context.setting_member_multiplier(people[0], home), 0.0);
        assert_eq!(context.setting_group(people[0], WORK), None);
    }

    #[test]
    fn contact_needs_someone_else_in_the_setting() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        context.add_setting_member(work, people[0]);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        // Alone at work: no contact there, and the multiplier is zero.
        assert_eq!(context.setting_member_multiplier(people[0], work), 0.0);
        assert_eq!(context.sample_setting_contact(people[0], work), None);
        // p1, p2 have no work group so their home share is 1.0 each (P_home = 2.5, M(p0) = 2.0).
        assert_eq!(context.setting_member_multiplier(people[0], home), 2.0);
        for _ in 0..20 {
            let contact = context.sample_setting_contact(people[0], home).unwrap();
            assert_ne!(contact, people[0]);
        }
        context.set_setting_member_active(home, people[0], false);
        assert_eq!(context.sample_setting(people[0]), Some((WORK, work)));
        assert_eq!(context.setting_group(people[0], HOME), None);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn sample_setting_by_rate_weights_the_ratio_by_the_multiplier() {
        // Home (alpha = 1): p0..p3 each at 0.6 -> P = 1.8, M(p0) = 1.2, rate = 0.72.
        // Work (alpha = 1): p0..p3 at 0.4, p3..p5 at 1.0 -> P = 3.2, M(p0) = 2.8, rate = 1.12.
        let (mut context, people) = context_with_work_alpha(5, 1.0);
        let home = home_for_all(&mut context, &people[..3]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.6), (WORK, 0.4)]));
        let total = context.current_setting_multiplier::<Setting>(people[0]);
        assert!((total - 1.84).abs() < 1e-12);
        assert!(total <= context.max_setting_multiplier::<Setting>(people[0]));

        let draws = 20_000;
        let mut at_home = 0;
        for _ in 0..draws {
            if sample_setting_by_rate::<Setting, _>(&context, people[0]) == Some((HOME, home)) {
                at_home += 1;
            }
        }
        let observed = f64::from(at_home) / f64::from(draws);
        assert!(
            (observed - 0.72 / 1.84).abs() < 0.02,
            "expected about {}, observed {observed}",
            0.72 / 1.84
        );

        // Someone with no group at home is always drawn at work.
        assert_eq!(
            sample_setting_by_rate::<Setting, _>(&context, people[4]),
            Some((WORK, work))
        );
    }

    #[test]
    fn sample_setting_by_rate_is_none_when_no_setting_has_a_rate() {
        // Alone at home: a ratio but a multiplier of 0.
        let (mut context, people) = context_with(1);
        home_for_all(&mut context, &people);
        assert_eq!(
            sample_setting_by_rate::<Setting, _>(&context, people[0]),
            None
        );
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            0.0
        );
        assert_eq!(
            sample_setting_by_rate::<Setting, _>(&context, people[0]),
            None
        );
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn weighted_contact_sampling_matches_shares_across_all_three_fast_paths() {
        let (mut context, people) = context_with_work_alpha(25, 1.0);
        // Small list group (size 3 <= 16), large list group (size 25 > 16), and population group.
        let home = home_for_all(&mut context, &people[..3]);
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
        // Give people[1] a 4x larger share than people[2] in home, work, and community.
        context.set_itinerary_modifier(
            people[1],
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([
                (HOME, 0.8),
                (WORK, 0.1),
                (COMMUNITY, 0.1),
            ])),
        );
        context.set_itinerary_modifier(
            people[2],
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([
                (HOME, 0.2),
                (WORK, 0.7),
                (COMMUNITY, 0.1),
            ])),
        );

        let draws = 20_000;

        // 1. Small list group (weighted scan): p0 draws p1 (share 0.8) vs p2 (share 0.2) -> 80/20.
        let mut p1_home = 0usize;
        for _ in 0..draws {
            if context.sample_setting_contact(people[0], home) == Some(people[1]) {
                p1_home += 1;
            }
        }
        assert!(
            (p1_home as f64 / draws as f64 - 0.8).abs() < 0.02,
            "small group weighted scan: expected 0.8, got {}",
            p1_home as f64 / draws as f64
        );

        // 2. Large list group (rejection path): p2 (share 0.7) vs p1 (share 0.1) -> 7:1 ratio.
        let mut p1_work = 0usize;
        let mut p2_work = 0usize;
        let work_other_total =
            group_effective_size(&context, work) - context.setting_member_share(people[0], work);
        for _ in 0..draws {
            let contact = context.sample_setting_contact(people[0], work).unwrap();
            if contact == people[1] {
                p1_work += 1;
            } else if contact == people[2] {
                p2_work += 1;
            }
        }
        let expected_p2_work = 0.7 / work_other_total;
        let expected_p1_work = 0.1 / work_other_total;
        assert!(
            (p2_work as f64 / draws as f64 - expected_p2_work).abs() < 0.015,
            "large group rejection p2: expected {expected_p2_work}, got {}",
            p2_work as f64 / draws as f64
        );
        assert!(
            (p1_work as f64 / draws as f64 - expected_p1_work).abs() < 0.01,
            "large group rejection p1: expected {expected_p1_work}, got {}",
            p1_work as f64 / draws as f64
        );

        // 3. Population group (rejection path) + add_entity invalidation after caching.
        let newcomer = context.add_entity(Person).unwrap();
        context.set_itinerary_modifier(
            newcomer,
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([(COMMUNITY, 1.0)])),
        );
        let comm_other_total = group_effective_size(&context, community)
            - context.setting_member_share(people[0], community);
        let expected_newcomer = 1.0 / comm_other_total;
        let mut newcomer_hits = 0usize;
        for _ in 0..draws {
            if context.sample_setting_contact(people[0], community) == Some(newcomer) {
                newcomer_hits += 1;
            }
        }
        assert!(
            (newcomer_hits as f64 / draws as f64 - expected_newcomer).abs() < 0.015,
            "population group rejection: expected {expected_newcomer}, got {}",
            newcomer_hits as f64 / draws as f64
        );
    }

    #[test]
    fn extreme_skew_population_and_large_list_group_fallback_terminates() {
        let (mut context, people) = context_with_work_alpha(40, 1.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());

        // Only people[0] (0.99999) and people[1] (1e-5) participate in work and community;
        // everyone else is 100% at home. Rejection would take millions of tries without fallback.
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        context.set_itinerary_modifier(
            people[0],
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([(WORK, 0.5), (COMMUNITY, 0.5)])),
        );
        context.set_itinerary_modifier(
            people[1],
            CustomItinerary,
            ItineraryModifier::new().replace(Itinerary::new([
                (HOME, 1.0 - 2e-5),
                (WORK, 1e-5),
                (COMMUNITY, 1e-5),
            ])),
        );

        for _ in 0..5 {
            assert_eq!(
                context.sample_setting_contact(people[0], work),
                Some(people[1])
            );
            assert_eq!(
                context.sample_setting_contact(people[0], community),
                Some(people[1])
            );
        }
        assert!(group_effective_size(&context, home) > 38.0);
    }
}
