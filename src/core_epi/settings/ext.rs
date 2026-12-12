use std::any::TypeId;
use std::cell::Cell;

use smallvec::SmallVec;

use super::itinerary::{Itinerary, ItineraryAssignment};
use super::sampling::sample_setting_with_share;
use super::store::{
    assert_valid_alpha, with_person_share_deltas, ExtraMember, Group, Member, SettingsStore,
    INACTIVE, NO_GROUP,
};
use super::{CoreEpiSettingsRng, SettingGroupId, SettingKind};
use crate::core_epi::itinerary_modifier::{
    ClearItineraryPolicy, ClearItineraryPolicyTarget, ItineraryModifier, ItineraryModifierEntry,
    ItineraryModifierHandle, ItineraryPolicyHandle, ItineraryPolicyRef, PersonItineraryModifierRef,
};
use crate::core_epi::modifier_kinds::ModifierKind;
use crate::entity::EntityId;
use crate::{Context, ContextBase, ContextEntitiesExt, ContextRandomExt};

/// Setting membership, itineraries and the quantities the transmission loop
/// needs from them. Methods with no setting or group argument take `S` as a
/// type parameter (`context.sample_setting::<Setting>(person)`).
pub trait SettingsExt:
    ContextBase + ContextRandomExt + ContextEntitiesExt + AsRef<Context> + AsMut<Context>
{
    /// Add a kind of setting called `name` with density exponent `alpha`.
    /// Kinds can be added at any time, up to [`MAX_SETTINGS`](super::MAX_SETTINGS).
    ///
    /// ```
    /// # use ixa::core_epi::SettingsExt;
    /// # use ixa::prelude::*;
    /// # define_entity!(Person);
    /// ixa::define_settings!(Place for Person);
    /// let mut context = Context::new();
    /// let household = context.add_setting_kind::<Place>("household", 1.0);
    /// let person = context.add_entity(Person).unwrap();
    /// let home = context.create_setting_group(household, ());
    /// context.add_setting_member(home, person);
    /// assert_eq!(context.setting_kind_by_name::<Place>("household"), Some(household));
    /// assert_eq!(context.setting_name(household), "household");
    /// ```
    ///
    /// # Panics
    ///
    /// If `alpha` is negative or not finite, the name is taken, or there are
    /// already [`MAX_SETTINGS`](super::MAX_SETTINGS) kinds.
    fn add_setting_kind<S: SettingKind>(&mut self, name: &str, alpha: f64) -> S {
        assert_valid_alpha(name, alpha);
        S::store_mut(self).add_kind(name.to_string(), Some(alpha))
    }

    /// Set the density exponent of `setting`. A kind declared in
    /// [`define_settings!`](crate::define_settings) needs this before its
    /// first group.
    ///
    /// # Panics
    ///
    /// If `alpha` is negative or not finite, or `setting` already has groups.
    fn set_setting_alpha<S: SettingKind>(&mut self, setting: S, alpha: f64) {
        let store = S::store_mut(self);
        let kind_index = setting.index();
        let name = &store.kinds[kind_index].name;
        assert_valid_alpha(name, alpha);
        assert!(
            store
                .groups
                .iter()
                .all(|group| usize::from(group.kind) != kind_index),
            "alpha of setting {name} cannot be set once it has groups"
        );
        store.kinds[kind_index].alpha = Some(alpha);
    }

    /// The kinds of `S`, in the order they were added.
    fn setting_kinds<S: SettingKind>(&self) -> Vec<S> {
        (0..S::store(self).kinds.len()).map(S::from_index).collect()
    }

    /// The kind called `name`, if one was added.
    fn setting_kind_by_name<S: SettingKind>(&self, name: &str) -> Option<S> {
        let index = S::store(self)
            .kinds
            .iter()
            .position(|kind| kind.name == name)?;
        Some(S::from_index(index))
    }

    /// The name of `setting`.
    fn setting_name<S: SettingKind>(&self, setting: S) -> &str {
        &S::store(self).kinds[setting.index()].name
    }

    /// Create an empty group of `setting` carrying `data` (pass `()` when
    /// `define_settings!` has no `data = ...`).
    ///
    /// # Panics
    ///
    /// If `setting` was declared in `define_settings!` and has no alpha yet.
    fn create_setting_group<S: SettingKind>(
        &mut self,
        setting: S,
        data: S::Data,
    ) -> SettingGroupId<S> {
        let store = S::store_mut(self);
        let kind = &store.kinds[setting.index()];
        assert!(
            kind.alpha.is_some(),
            "setting {} has no alpha: call `set_setting_alpha` before creating its groups",
            kind.name
        );
        store.groups.push(Group {
            kind: setting.index() as u8,
            active: true,
            members: SmallVec::new(),
            assigned: 0,
            max_size: 0,
            participation: Cell::new(None),
            data,
        });
        SettingGroupId::new(u32::try_from(store.groups.len() - 1).expect("too many setting groups"))
    }

    /// Open (`true`) or close (`false`) `group`. Closing a group makes its
    /// members inactive there (size 0, multiplier 0, skipped during sampling)
    /// while preserving its member list and `max_size`, so reopening restores
    /// everyone without reforecasting. Note: when participation caches are
    /// active, toggling a list group updates cached shares for its members
    /// (`O(members)`), and toggling a population group invalidates cached
    /// participation summaries.
    fn set_setting_group_active<S: SettingKind>(&mut self, group: SettingGroupId<S>, active: bool) {
        S::store(self).sync_time_transitions(self.as_ref());
        let group_idx = group.index;
        let (was_active, is_pop, cached) = {
            let store = S::store(self);
            let record = store.group(group_idx);
            let setting = S::from_index(usize::from(record.kind));
            (
                record.active,
                store.is_population_group(setting, group_idx),
                store.any_participation_cached.get(),
            )
        };
        if was_active == active {
            return;
        }
        if !cached || is_pop {
            let store = S::store_mut(self);
            let record = store.group_mut(group_idx);
            record.active = active;
            record.invalidate_cache();
            if active {
                store.closed_groups -= 1;
            } else {
                store.closed_groups += 1;
            }
            if is_pop {
                store.invalidate_all_participation();
            }
            return;
        }
        let now = self.get_current_time();
        let population = self.get_entity_count::<S::Entity>();
        let members: Vec<EntityId<S::Entity>> = S::store(self)
            .group(group_idx)
            .members
            .iter()
            .map(|&idx| EntityId::new(idx as usize))
            .collect();
        let befores: Vec<SmallVec<[(u32, f64); 4]>> = members
            .iter()
            .map(|&person| S::store(self).active_shares_at(self.as_ref(), person, now))
            .collect();
        {
            let store = S::store_mut(self);
            let record = store.group_mut(group_idx);
            record.active = active;
            record.invalidate_cache();
            if active {
                store.closed_groups -= 1;
            } else {
                store.closed_groups += 1;
            }
        }
        let store = S::store(self);
        for (person, before) in members.into_iter().zip(befores) {
            let after = store.active_shares_at(self.as_ref(), person, now);
            store.apply_share_deltas(population, &before, &after);
        }
        store.cache_time.set(now);
    }

    /// Whether `group` is currently open.
    fn is_setting_group_active<S: SettingKind>(&self, group: SettingGroupId<S>) -> bool {
        S::store(self).group(group.index).active
    }

    /// Borrow the data stored on `group`.
    fn setting_group_data<S: SettingKind>(&self, group: SettingGroupId<S>) -> &S::Data {
        &S::store(self).group(group.index).data
    }

    /// Mutably borrow the data stored on `group`.
    fn setting_group_data_mut<S: SettingKind>(&mut self, group: SettingGroupId<S>) -> &mut S::Data {
        &mut S::store_mut(self).group_mut(group.index).data
    }

    /// Every group of `setting`, in creation order.
    fn setting_groups<S: SettingKind>(&self, setting: S) -> Vec<SettingGroupId<S>> {
        let target = setting.index() as u8;
        S::store(self)
            .groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.kind == target)
            .map(|(index, _)| SettingGroupId::new(index as u32))
            .collect()
    }

    /// Make `setting` a single group that every person is in, with no member
    /// list. Anyone added to another group of this kind leaves it until they
    /// are added back.
    ///
    /// # Panics
    ///
    /// If `setting` already has a population group.
    fn create_population_setting_group<S: SettingKind>(
        &mut self,
        setting: S,
        data: S::Data,
    ) -> SettingGroupId<S> {
        assert!(
            S::store(self).kinds[setting.index()]
                .population_group
                .is_none(),
            "setting {setting:?} already has a population group"
        );
        let group = self.create_setting_group(setting, data);
        let store = S::store_mut(self);
        store.kinds[setting.index()].population_group = Some(group.index);
        store.invalidate_all_participation();
        group
    }

    /// Add `person` to `group` with default weight `1.0`. A person may belong
    /// to multiple groups of the same kind; their itinerary share for that
    /// kind splits across their active open groups in proportion to weight.
    /// Adding them to a group they are already in updates its weight to `1.0`.
    /// Adding them to a population group removes all list groups of that kind.
    fn add_setting_member<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
    ) {
        self.add_setting_member_weighted(group, person, 1.0);
    }

    /// Add `person` to `group` with relative `weight` within `group`'s kind
    /// (for example, `3.0` at one school and `2.0` at another for a 60/40
    /// split of the `School` itinerary share).
    ///
    /// # Panics
    ///
    /// If `weight` is not finite and positive.
    fn add_setting_member_weighted<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
        weight: f64,
    ) {
        assert!(
            weight.is_finite() && weight > 0.0,
            "setting member weight must be finite and positive, got {weight}"
        );
        let group_idx = group.index;
        with_person_share_deltas::<S, _, _>(self, person, |store| {
            let setting = S::from_index(usize::from(store.group(group_idx).kind));
            if store.is_population_group(setting, group_idx) {
                // Remove all list groups of this kind so `person` falls back to the population group.
                let primary = store.member(person, setting);
                if primary.group != NO_GROUP {
                    let mut to_remove: SmallVec<[u32; 4]> = SmallVec::new();
                    to_remove.push(primary.group);
                    if !store.extra_memberships.is_empty() {
                        let kind_idx = setting.index() as u8;
                        if let Some(extras) = store.extra_memberships.get(person) {
                            for extra in extras {
                                if extra.kind == kind_idx {
                                    to_remove.push(extra.member.group);
                                }
                            }
                        }
                    }
                    for existing_group in to_remove {
                        store.remove_list_membership(person, setting, existing_group);
                    }
                }
            } else {
                let primary = store.member(person, setting);
                if primary.group == group_idx {
                    store.set_primary_weight(person, setting, weight);
                } else {
                    let mut updated_extra = false;
                    if !store.extra_memberships.is_empty() {
                        if let Some(extras) = store.extra_memberships.get_mut(person) {
                            if let Some(extra) = extras
                                .iter_mut()
                                .find(|extra| extra.member.group == group_idx)
                            {
                                extra.weight = weight;
                                updated_extra = true;
                            }
                        }
                    }
                    if !updated_extra {
                        let new_member = Member {
                            group: group_idx,
                            position: INACTIVE,
                        };
                        if primary.group == NO_GROUP {
                            store.kinds[setting.index()].in_list_groups += 1;
                            *store.member_mut(person, setting) = new_member;
                            store.set_primary_weight(person, setting, weight);
                        } else {
                            store
                                .extra_memberships
                                .get_or_insert_with(person, SmallVec::new)
                                .push(ExtraMember {
                                    kind: setting.index() as u8,
                                    weight,
                                    member: new_member,
                                });
                        }
                        store.group_mut(group_idx).record_assigned();
                        store.activate_in_group(person, setting, group_idx);
                    }
                }
            }
        });
    }

    /// Remove `person` from `group`. Returns `true` if `person` was a member.
    ///
    /// # Panics
    ///
    /// If `group` is a population group.
    fn remove_setting_member<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
    ) -> bool {
        let group_idx = group.index;
        with_person_share_deltas::<S, _, _>(self, person, |store| {
            let setting = S::from_index(usize::from(store.group(group_idx).kind));
            assert!(
                !store.is_population_group(setting, group_idx),
                "cannot remove {person:?} from the population group of setting {setting:?}"
            );
            store.remove_list_membership(person, setting, group_idx)
        })
    }

    /// Mark `person` active (`true`) or inactive (`false`) in `group`.
    ///
    /// # Panics
    ///
    /// If `group` is a population group, where individual members cannot be
    /// deactivated.
    fn set_setting_member_active<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
        active: bool,
    ) {
        let group_idx = group.index;
        with_person_share_deltas::<S, _, _>(self, person, |store| {
            let setting = S::from_index(usize::from(store.group(group_idx).kind));
            assert!(
                !store.is_population_group(setting, group_idx),
                "cannot deactivate {person:?} in the population group of setting {setting:?}"
            );
            if active {
                store.activate_in_group(person, setting, group_idx);
            } else {
                store.deactivate_in_group(person, setting, group_idx);
            }
        });
    }

    /// The active people in `group` now (empty if `group` is closed); for a
    /// population group, everyone without a list group of that kind.
    fn setting_group_members<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
    ) -> Vec<EntityId<S::Entity>> {
        let group_idx = group.index;
        let store = S::store(self);
        let record = store.group(group_idx);
        if !record.active {
            return Vec::new();
        }
        let setting = S::from_index(usize::from(record.kind));
        if store.is_population_group(setting, group_idx) {
            self.get_entity_iterator::<S::Entity>()
                .filter(|&person| store.member(person, setting).group == NO_GROUP)
                .collect()
        } else {
            record
                .members
                .iter()
                .map(|&index| EntityId::new(index as usize))
                .collect()
        }
    }

    /// `person`'s first active open group of `setting`, if they are in one now.
    fn setting_group<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Option<SettingGroupId<S>> {
        S::store(self)
            .first_active_group_of(person, setting)
            .map(SettingGroupId::new)
    }

    /// Every active open group of `setting` that `person` is in now.
    fn setting_groups_of<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Vec<SettingGroupId<S>> {
        S::store(self)
            .active_groups_of(person, setting)
            .into_iter()
            .map(|(idx, _)| SettingGroupId::new(idx))
            .collect()
    }

    /// Every group of `setting` assigned to `person`, including inactive
    /// memberships and closed groups.
    fn assigned_setting_groups<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Vec<SettingGroupId<S>> {
        S::store(self)
            .assigned_groups_of(person, setting)
            .into_iter()
            .map(SettingGroupId::new)
            .collect()
    }

    /// Whether `group` is open and `person` is currently an active member of it.
    fn is_setting_member_active<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
    ) -> bool {
        S::store(self).is_member_active(group.index, person)
    }

    /// Active member count of `group` now (0 if `group` is closed).
    fn setting_group_size<S: SettingKind>(&self, group: SettingGroupId<S>) -> usize {
        let store = S::store(self);
        let record = store.group(group.index);
        if !record.active {
            return 0;
        }
        let setting = S::from_index(usize::from(record.kind));
        if store.is_population_group(setting, group.index) {
            store.population_group_size(setting, self.get_entity_count::<S::Entity>())
        } else {
            record.members.len()
        }
    }

    /// Effective present size `P_g = sum_{m in g} pi_{m, g}` of `group` now
    /// (0.0 if closed or no active members have positive share).
    fn setting_group_effective_size<S: SettingKind>(&self, group: SettingGroupId<S>) -> f64 {
        let group_idx = group.index;
        let store = S::store(self);
        let setting = S::from_index(usize::from(store.group(group_idx).kind));
        store
            .group_participation(self.as_ref(), setting, group_idx)
            .total
    }

    /// Number of active members of `group` currently having positive itinerary
    /// share there (0 if closed).
    fn setting_group_participants<S: SettingKind>(&self, group: SettingGroupId<S>) -> usize {
        let group_idx = group.index;
        let store = S::store(self);
        let setting = S::from_index(usize::from(store.group(group_idx).kind));
        store
            .group_participation(self.as_ref(), setting, group_idx)
            .participants as usize
    }

    /// Where base itineraries come from before itinerary modifiers and policies:
    /// an [`Itinerary`] for all, an [`ItineraryAssignment`], or a closure
    /// `Fn(&Context, EntityId) -> Itinerary` per person.
    fn set_itinerary_assignment<S: SettingKind>(
        &mut self,
        assignment: impl Into<ItineraryAssignment<S>>,
    ) {
        let mut assignment = assignment.into();
        let subscribe = assignment.subscribe.take();
        let prev_unsubscribe = S::store_mut(self).unsubscribe_assignment.take();
        if let Some(unsubscribe) = prev_unsubscribe {
            unsubscribe(self.as_mut());
        }
        {
            let store = S::store_mut(self);
            store.assignment = Some(assignment);
            store.invalidate_all_participation();
        }
        if let Some(subscribe) = subscribe {
            let unsubscribe = subscribe(self.as_mut());
            S::store_mut(self).unsubscribe_assignment = Some(unsubscribe);
        }
    }

    /// Set a per-person itinerary modifier of `kind` on `person`, replacing any
    /// earlier per-person itinerary modifier of `kind` on them. An empty
    /// (ungrouped) or already-ended `effect` removes it.
    fn set_itinerary_modifier<S: SettingKind>(
        &mut self,
        person: EntityId<S::Entity>,
        kind: impl ModifierKind,
        effect: ItineraryModifier<S>,
    ) -> ItineraryModifierHandle {
        let key = kind.key();
        let now = self.get_current_time();
        let generation = {
            let store = S::store_mut(self);
            let generation = store.modifier_set_count;
            store.modifier_set_count = store.modifier_set_count.wrapping_add(1);
            generation
        };
        let entry = ItineraryModifierEntry::from_modifier(
            self.as_mut(),
            key,
            generation,
            now,
            Some(person),
            effect,
        );
        let inserted = entry.is_some();
        let transition_times = entry
            .as_ref()
            .map_or([None, None], ItineraryModifierEntry::transition_times);
        let mut unsubscribes = Vec::new();
        with_person_share_deltas::<S, _, _>(self, person, |store| {
            if let Some(new_entry) = entry {
                let list = store
                    .person_modifiers
                    .get_or_insert_with(person, SmallVec::new);
                if let Some(pos) = list.iter().position(|existing| existing.key == key) {
                    let old = std::mem::replace(&mut list[pos], new_entry);
                    old.drain_unsubscribes(&mut unsubscribes);
                } else {
                    list.push(new_entry);
                }
                store.schedule_person_transitions(person, transition_times, now);
            } else if let Some(list) = store.person_modifiers.get_mut(person) {
                if let Some(pos) = list.iter().position(|existing| existing.key == key) {
                    let old = list.swap_remove(pos);
                    old.drain_unsubscribes(&mut unsubscribes);
                }
                if list.is_empty() {
                    let _ = store.person_modifiers.remove(person);
                }
            }
        });
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
        if inserted {
            ItineraryModifierHandle::new::<S>(person.0, key, generation)
        } else {
            ItineraryModifierHandle::EMPTY
        }
    }

    /// Remove the per-person itinerary modifier of `kind` on `person`, if any.
    fn remove_itinerary_modifier<S: SettingKind>(
        &mut self,
        person: EntityId<S::Entity>,
        kind: impl ModifierKind,
    ) {
        let key = kind.key();
        let mut unsubscribes = Vec::new();
        with_person_share_deltas::<S, _, _>(self, person, |store| {
            if let Some(list) = store.person_modifiers.get_mut(person) {
                if let Some(pos) = list.iter().position(|existing| existing.key == key) {
                    let old = list.swap_remove(pos);
                    old.drain_unsubscribes(&mut unsubscribes);
                }
                if list.is_empty() {
                    let _ = store.person_modifiers.remove(person);
                }
            }
        });
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
    }

    /// Clear the specific per-person itinerary modifier installation
    /// identified by `handle` without affecting newer replacements of the same
    /// kind.
    fn clear_itinerary_modifier<S: SettingKind>(&mut self, handle: ItineraryModifierHandle) {
        let ItineraryModifierHandle(Some(PersonItineraryModifierRef {
            setting,
            person,
            key,
            generation,
        })) = handle
        else {
            return;
        };
        assert_eq!(
            setting,
            TypeId::of::<S>(),
            "itinerary modifier handle belongs to a different setting type"
        );
        let person_id = EntityId::new(person);
        let mut unsubscribes = Vec::new();
        with_person_share_deltas::<S, _, _>(self, person_id, |store| {
            if let Some(list) = store.person_modifiers.get_mut(person_id) {
                if let Some(pos) = list
                    .iter()
                    .position(|existing| existing.key == key && existing.generation == generation)
                {
                    let old = list.swap_remove(pos);
                    old.drain_unsubscribes(&mut unsubscribes);
                }
                if list.is_empty() {
                    let _ = store.person_modifiers.remove(person_id);
                }
            }
        });
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
    }

    /// Clear per-person itinerary modifiers of `kind` across every person.
    fn clear_all_itinerary_modifiers<S: SettingKind>(&mut self, kind: impl ModifierKind) {
        let key = kind.key();
        let mut unsubscribes = Vec::new();
        let people: Vec<EntityId<S::Entity>> = S::store(self)
            .person_modifiers
            .iter()
            .filter(|(_, list)| list.iter().any(|entry| entry.key == key))
            .map(|(person, _)| person)
            .collect();
        for person in people {
            with_person_share_deltas::<S, _, _>(self, person, |store| {
                if let Some(list) = store.person_modifiers.get_mut(person) {
                    if let Some(pos) = list.iter().position(|existing| existing.key == key) {
                        let old = list.swap_remove(pos);
                        old.drain_unsubscribes(&mut unsubscribes);
                    }
                    if list.is_empty() {
                        let _ = store.person_modifiers.remove(person);
                    }
                }
            });
        }
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
    }

    /// Set a population itinerary policy of `kind`, replacing any earlier
    /// itinerary policy of `kind`. An empty (ungrouped) or already-ended
    /// `effect` removes it.
    fn set_itinerary_policy<S: SettingKind>(
        &mut self,
        kind: impl ModifierKind,
        effect: ItineraryModifier<S>,
    ) -> ItineraryPolicyHandle {
        let key = kind.key();
        let now = self.get_current_time();
        let generation = {
            let store = S::store_mut(self);
            let generation = store.modifier_set_count;
            store.modifier_set_count = store.modifier_set_count.wrapping_add(1);
            generation
        };
        let entry = ItineraryModifierEntry::from_modifier(
            self.as_mut(),
            key,
            generation,
            now,
            None,
            effect,
        );
        let inserted = entry.is_some();
        let mut unsubscribes = Vec::new();
        {
            let store = S::store_mut(self);
            let position = store
                .policies
                .iter()
                .position(|existing| existing.key == key);
            match (position, entry) {
                (Some(pos), Some(new_entry)) => {
                    let old = std::mem::replace(&mut store.policies[pos], new_entry);
                    old.drain_unsubscribes(&mut unsubscribes);
                }
                (None, Some(new_entry)) => store.policies.push(new_entry),
                (Some(pos), None) => {
                    let old = store.policies.swap_remove(pos);
                    old.drain_unsubscribes(&mut unsubscribes);
                }
                (None, None) => {}
            }
            store.refresh_policy_transition(now);
            store.invalidate_all_participation();
        }
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
        if inserted {
            ItineraryPolicyHandle::new::<S>(key, generation)
        } else {
            ItineraryPolicyHandle::EMPTY
        }
    }

    /// Clear an itinerary policy: pass an [`ItineraryPolicyHandle`] to clear
    /// only that installation, or a [`ModifierKind`] to clear the policy of
    /// that kind.
    fn clear_itinerary_policy<S: SettingKind>(&mut self, target: impl ClearItineraryPolicy) {
        let now = self.get_current_time();
        let mut unsubscribes = Vec::new();
        {
            let store = S::store_mut(self);
            let removed = match target.clear_itinerary_policy_target() {
                ClearItineraryPolicyTarget::Handle(ItineraryPolicyHandle(None)) => false,
                ClearItineraryPolicyTarget::Handle(ItineraryPolicyHandle(Some(
                    ItineraryPolicyRef {
                        setting,
                        key,
                        generation,
                    },
                ))) => {
                    assert_eq!(
                        setting,
                        TypeId::of::<S>(),
                        "itinerary policy handle belongs to a different setting type"
                    );
                    if let Some(pos) = store.policies.iter().position(|existing| {
                        existing.key == key && existing.generation == generation
                    }) {
                        let old = store.policies.swap_remove(pos);
                        old.drain_unsubscribes(&mut unsubscribes);
                        true
                    } else {
                        false
                    }
                }
                ClearItineraryPolicyTarget::Kind(key) => {
                    if let Some(pos) = store
                        .policies
                        .iter()
                        .position(|existing| existing.key == key)
                    {
                        let old = store.policies.swap_remove(pos);
                        old.drain_unsubscribes(&mut unsubscribes);
                        true
                    } else {
                        false
                    }
                }
            };
            if removed {
                store.refresh_policy_transition(now);
                store.invalidate_all_participation();
            }
        }
        for unsubscribe in unsubscribes {
            unsubscribe(self.as_mut());
        }
    }

    /// `person`'s effective itinerary now (base assignment after all active
    /// itinerary policies and per-person itinerary modifiers), or `None`.
    fn itinerary<S: SettingKind>(&self, person: EntityId<S::Entity>) -> Option<Itinerary<S>> {
        S::store(self).itinerary(self.as_ref(), person)
    }

    /// `person`'s normalized effective share `pi_{person, group}` in `group`
    /// now (0.0 if inactive, closed, or without an itinerary).
    fn setting_member_share<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        group: SettingGroupId<S>,
    ) -> f64 {
        let group_idx = group.index;
        let store = S::store(self);
        let setting = S::from_index(usize::from(store.group(group_idx).kind));
        store.person_share_in_group(self.as_ref(), person, setting, group_idx)
    }

    /// `person`'s participation-symmetric multiplier
    /// `(P_g - pi_{person, g}) * P_g^(alpha - 1)` in `group` now (0.0 if
    /// inactive, closed, or alone).
    fn setting_member_multiplier<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        group: SettingGroupId<S>,
    ) -> f64 {
        let group_idx = group.index;
        let store = S::store(self);
        let setting = S::from_index(usize::from(store.group(group_idx).kind));
        let participation = store.group_participation(self.as_ref(), setting, group_idx);
        let my_share = store.person_share_in_group(self.as_ref(), person, setting, group_idx);
        SettingsStore::<S>::member_multiplier_from_participation(participation, my_share)
    }

    /// Factor on `person`'s intrinsic infectiousness now, over all their
    /// settings: `sum_g pi_{person, g} * (P_g - pi_{person, g}) * P_g^(alpha - 1)`;
    /// 0 without an itinerary or any active open group with other participants.
    fn current_setting_multiplier<S: SettingKind>(&self, person: EntityId<S::Entity>) -> f64 {
        let store = S::store(self);
        let shares = store.active_shares(self.as_ref(), person);
        let mut total = 0.0;
        for &(group_idx, my_share) in &shares {
            let setting = S::from_index(usize::from(store.group(group_idx).kind));
            let participation = store.group_participation(self.as_ref(), setting, group_idx);
            total += my_share
                * SettingsStore::<S>::member_multiplier_from_participation(participation, my_share);
        }
        total
    }

    /// Upper bound on `person`'s multiplier in any setting: the largest any
    /// of their groups can reach at its largest ever size, regardless of
    /// itineraries, weights, closures, or itinerary modifiers. Call
    /// [`reforecast_transmission`](crate::core_epi::TransmissionManager::reforecast_transmission)
    /// when a group exceeds its previous max size, when joining a group, when
    /// reactivating in a group that grew while inactive, or when a population
    /// group grows (see the `core_epi` topic in the book).
    fn max_setting_multiplier<S: SettingKind>(&self, person: EntityId<S::Entity>) -> f64 {
        let store = S::store(self);
        let population = self.get_entity_count::<S::Entity>();
        let mut max_multiplier = 0.0_f64;
        for index in 0..store.kinds.len() {
            let setting = S::from_index(index);
            let primary = store.member(person, setting);
            let group = if primary.group == NO_GROUP {
                store.kinds[index].population_group
            } else {
                Some(primary.group)
            };
            if let Some(group) = group {
                let largest = store.group_largest_multiplier(group, setting, population);
                max_multiplier = max_multiplier.max(largest);
            }
        }
        if !store.extra_memberships.is_empty() {
            if let Some(extras) = store.extra_memberships.get(person) {
                for extra in extras {
                    let setting = S::from_index(extra.kind as usize);
                    let largest =
                        store.group_largest_multiplier(extra.member.group, setting, population);
                    max_multiplier = max_multiplier.max(largest);
                }
            }
        }
        max_multiplier
    }

    /// Draw a setting and active open group for `person` by itinerary ratio
    /// (splitting a kind's share across multiple active groups of that kind in
    /// proportion to membership weight). `None` without an itinerary or any
    /// active open group.
    fn sample_setting<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
    ) -> Option<(S, SettingGroupId<S>)> {
        let (setting, group_idx, _) = sample_setting_with_share::<S, _>(self, person)?;
        Some((setting, SettingGroupId::new(group_idx)))
    }

    /// A random member of `group` other than `person`, or `None` if `group` is
    /// closed or has nobody else.
    fn sample_setting_contact<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        group: SettingGroupId<S>,
    ) -> Option<EntityId<S::Entity>> {
        let group_idx = group.index;
        let store = S::store(self);
        let setting = S::from_index(usize::from(store.group(group_idx).kind));
        self.sample(CoreEpiSettingsRng, |rng| {
            store.sample_contact_in_group(self.as_ref(), rng, person, setting, group_idx)
        })
    }
}

impl SettingsExt for Context {}

#[cfg(test)]
mod tests {
    use crate::core_epi::settings::test_support::*;
    use crate::core_epi::settings::{
        Itinerary, SettingGroupId, SettingKind, SettingsExt, MAX_SETTINGS,
    };
    use crate::define_settings;
    use crate::prelude::*;

    #[test]
    fn kind_index_and_name() {
        let (context, _) = context_with(0);
        assert_eq!(
            context.setting_kinds::<Setting>(),
            vec![HOME, WORK, COMMUNITY]
        );
        assert_eq!(WORK.index(), 1);
        assert_eq!(context.setting_kind_by_name::<Setting>("Work"), Some(WORK));
        assert_eq!(context.setting_kind_by_name::<Setting>("School"), None);
        assert_eq!(context.setting_name(COMMUNITY), "Community");
    }

    #[test]
    fn moving_groups_updates_both_member_lists() {
        let (mut context, people) = context_with(3);
        let a = home_for_all(&mut context, &people);
        let b = context.create_setting_group(HOME, ());
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert!(context.remove_setting_member(a, people[2]));
        assert!(!context.remove_setting_member(a, people[2]));
        context.add_setting_member(b, people[2]);
        context.add_setting_member(b, people[2]);
        assert_eq!(context.setting_group(people[2], HOME), Some(b));
        assert_eq!(context.setting_group(people[0], HOME), Some(a));
        assert_eq!(context.setting_group_size(a), 2);
        assert_eq!(context.setting_group_size(b), 1);
        for _ in 0..20 {
            let contact = context.sample_setting_contact(people[0], a).unwrap();
            assert_eq!(contact, people[1]);
        }
    }

    #[test]
    fn deactivating_one_group_keeps_other_groups_of_the_same_kind_active() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let first_workplace = context.create_setting_group(WORK, ());
        let second_workplace = context.create_setting_group(WORK, ());
        context.add_setting_member(first_workplace, people[0]);
        context.add_setting_member(first_workplace, people[1]);
        context.add_setting_member(second_workplace, people[0]);
        context.add_setting_member(second_workplace, people[2]);
        context.add_setting_member(second_workplace, people[3]);
        context.set_itinerary_assignment(Itinerary::new([(WORK, 1.0)]));

        context.set_setting_member_active(first_workplace, people[0], false);
        assert_eq!(
            context.setting_groups_of(people[0], WORK),
            vec![second_workplace]
        );
        assert_eq!(
            context.setting_member_multiplier(people[1], first_workplace),
            0.0
        );
        assert_eq!(
            context.setting_member_multiplier(people[0], second_workplace),
            2.0
        );

        context.set_setting_member_active(first_workplace, people[0], true);
        assert_eq!(
            context.setting_groups_of(people[0], WORK),
            vec![first_workplace, second_workplace]
        );
        // people[0] splits 0.5 / 0.5 across the two workplaces; others are at 1.0.
        assert_eq!(
            context.setting_member_multiplier(people[0], first_workplace),
            1.0
        );
        assert_eq!(
            context.setting_member_multiplier(people[1], first_workplace),
            0.5
        );
        assert_eq!(
            context.setting_member_multiplier(people[0], second_workplace),
            2.0
        );
    }

    #[test]
    fn restore_puts_a_member_back_in_the_remembered_group() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        context.set_setting_member_active(home, people[1], false);
        context.set_setting_member_active(home, people[1], false);
        assert_eq!(context.setting_group(people[1], HOME), None);
        assert_eq!(context.setting_group_size(home), 2);
        context.set_setting_member_active(home, people[1], true);
        assert_eq!(context.setting_group(people[1], HOME), Some(home));
        assert_eq!(context.setting_group_size(home), 3);
        // Never a member: nothing to restore.
        context.set_setting_member_active(work, people[1], true);
        assert_eq!(context.setting_group(people[1], WORK), None);
    }

    #[test]
    #[should_panic(expected = "population group")]
    fn cannot_leave_a_population_group() {
        let (mut context, people) = context_with(1);
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_setting_member_active(community, people[0], false);
    }

    #[test]
    fn groups_by_key_are_created_once_with_id_registry() {
        let (mut context, _) = context_with(0);
        let mut homes: IdRegistry<u64, SettingGroupId<Setting>> = IdRegistry::new();
        let a = homes.get_or_create(&mut context, 7, |ctx| ctx.create_setting_group(HOME, ()));
        let b = homes.get_or_create(&mut context, 8, |ctx| ctx.create_setting_group(HOME, ()));
        assert_ne!(a, b);
        assert_eq!(
            homes.get_or_create(&mut context, 7, |ctx| ctx.create_setting_group(HOME, ())),
            a
        );
        assert_eq!(homes.get(&8), Some(b));
        assert_eq!(homes.get(&9), None);
        // Owned and borrowed strings share keys via get_or_create_ref.
        let mut named: IdRegistry<String, SettingGroupId<Setting>> = IdRegistry::new();
        let s = named.get_or_create_ref(&mut context, "HH1", |ctx| {
            ctx.create_setting_group(HOME, ())
        });
        assert_eq!(named.get("HH1"), Some(s));
    }

    #[test]
    #[should_panic(expected = "already exists")]
    fn kind_names_are_unique() {
        let (mut context, _) = context_with(0);
        context.add_setting_kind::<Setting>("Home", 0.0);
    }

    #[test]
    #[should_panic(expected = "at most")]
    fn kinds_are_capped() {
        let mut context = Context::new();
        for i in 0..=MAX_SETTINGS {
            context.add_setting_kind::<Setting>(&format!("kind {i}"), 1.0);
        }
    }

    #[test]
    fn group_members_lists_who_is_in_a_group_now() {
        let (mut context, people) = context_with(4);
        let home = home_for_all(&mut context, &people[..3]);
        context.set_setting_member_active(home, people[1], false);
        assert_eq!(
            context.setting_group_members(home),
            vec![people[0], people[2]]
        );
        let community = context.create_population_setting_group(COMMUNITY, ());
        assert_eq!(context.setting_group_members(community), people);
    }

    #[test]
    fn moving_back_to_the_population_group_forgets_the_list_group() {
        let (mut context, people) = context_with(3);
        let everyone = context.create_population_setting_group(COMMUNITY, ());
        let bubble = context.create_setting_group(COMMUNITY, ());
        context.add_setting_member(bubble, people[0]);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(bubble));

        context.add_setting_member(everyone, people[0]);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(everyone));
        assert_eq!(context.setting_group_size(everyone), 3);
        assert!(context.setting_group_members(bubble).is_empty());
        // Nothing left to restore them to.
        context.set_setting_member_active(bubble, people[0], true);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(everyone));
    }

    #[test]
    fn a_population_group_excludes_people_with_a_list_group() {
        let (mut context, people) = context_with(4);
        let everyone = context.create_population_setting_group(COMMUNITY, ());
        let bubble = context.create_setting_group(COMMUNITY, ());
        context.add_setting_member(bubble, people[0]);
        context.add_setting_member(bubble, people[1]);
        // Removed from the bubble, they are still not in the community.
        context.set_setting_member_active(bubble, people[1], false);
        context.set_itinerary_assignment(Itinerary::new([(COMMUNITY, 1.0)]));

        assert_eq!(context.setting_group_size(everyone), 2);
        assert_eq!(
            context.setting_group_members(everyone),
            vec![people[2], people[3]]
        );
        for _ in 0..50 {
            assert_eq!(
                context.sample_setting_contact(people[2], everyone),
                Some(people[3])
            );
        }

        // Alone in the community once the last other person leaves it.
        context.add_setting_member(bubble, people[3]);
        assert_eq!(context.setting_group_size(everyone), 1);
        assert_eq!(context.sample_setting_contact(people[2], everyone), None);
        assert_eq!(context.setting_member_multiplier(people[2], everyone), 0.0);

        // Back in: the bubble forgets them and the community counts them.
        context.add_setting_member(everyone, people[1]);
        assert_eq!(context.setting_group_size(everyone), 2);
        assert_eq!(
            context.sample_setting_contact(people[2], everyone),
            Some(people[1])
        );
        // Someone new is in the community from the start.
        context.add_entity(Person).unwrap();
        assert_eq!(context.setting_group_size(everyone), 3);
    }

    #[test]
    #[should_panic(expected = "already has a population group")]
    fn a_kind_has_one_population_group() {
        let (mut context, _) = context_with(1);
        context.create_population_setting_group(COMMUNITY, ());
        context.create_population_setting_group(COMMUNITY, ());
    }

    define_settings!(Place for Person { House, Office = "office", Town });

    #[test]
    fn declared_kinds_are_constants_in_declaration_order() {
        let mut context = Context::new();
        assert_eq!(
            context.setting_kinds::<Place>(),
            [Place::House, Place::Office, Place::Town]
        );
        assert_eq!(Place::Office.index(), 1);
        assert_eq!(context.setting_name(Place::House), "House");
        assert_eq!(context.setting_name(Place::Office), "office");
        assert_eq!(
            context.setting_kind_by_name::<Place>("office"),
            Some(Place::Office)
        );

        // Kinds added at run time follow the declared ones.
        let church = context.add_setting_kind::<Place>("church", 0.5);
        assert_eq!(church.index(), 3);
        let described = match church {
            Place::House => "house",
            Place::Office => "office",
            _ => "other",
        };
        assert_eq!(described, "other");
    }

    #[test]
    fn a_declared_kind_works_once_its_alpha_is_set() {
        let mut context = Context::new();
        context.init_random(7);
        let people: Vec<PersonId> = (0..3)
            .map(|_| context.add_entity(Person).unwrap())
            .collect();
        context.set_setting_alpha(Place::House, 1.0);
        context.set_setting_alpha(Place::Town, 0.0);
        let house = context.create_setting_group(Place::House, ());
        for &person in &people {
            context.add_setting_member(house, person);
        }
        let town = context.create_population_setting_group(Place::Town, ());
        context.set_itinerary_assignment(Itinerary::new([(Place::House, 0.5), (Place::Town, 0.5)]));

        // House (alpha = 1): P = 1.5, M(p0) = 1.0. Town (alpha = 0): P = 1.5, M(p0) = 2/3.
        assert!((context.setting_member_multiplier(people[0], house) - 1.0).abs() < 1e-12);
        assert!((context.setting_member_multiplier(people[0], town) - 2.0 / 3.0).abs() < 1e-12);
        // Office has no alpha and no groups, so it takes no part.
        assert_eq!(context.setting_group(people[0], Place::Office), None);
        assert!((context.current_setting_multiplier::<Place>(people[0]) - 5.0 / 6.0).abs() < 1e-12);
        assert_eq!(context.max_setting_multiplier::<Place>(people[0]), 2.0);
    }

    #[test]
    fn a_declared_kinds_alpha_can_be_set_again_before_it_has_groups() {
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..3)
            .map(|_| context.add_entity(Person).unwrap())
            .collect();
        context.set_setting_alpha(Place::House, 1.0);
        context.set_setting_alpha(Place::House, 0.0);
        let house = context.create_setting_group(Place::House, ());
        for &person in &people {
            context.add_setting_member(house, person);
        }
        context.set_itinerary_assignment(Itinerary::new([(Place::House, 1.0)]));
        assert!((context.setting_member_multiplier(people[0], house) - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    #[should_panic(expected = "setting office has no alpha")]
    fn a_declared_kind_needs_an_alpha_before_its_first_group() {
        let mut context = Context::new();
        context.create_setting_group(Place::Office, ());
    }

    #[test]
    #[should_panic(expected = "alpha of setting House cannot be set once it has groups")]
    fn alpha_cannot_be_set_once_a_kind_has_groups() {
        let mut context = Context::new();
        context.set_setting_alpha(Place::House, 1.0);
        context.create_setting_group(Place::House, ());
        context.set_setting_alpha(Place::House, 0.5);
    }

    #[derive(Default, Debug, PartialEq)]
    struct TaggedPlaceData {
        label: String,
    }

    define_settings!(TaggedPlace for Person { School, Workplace }, data = TaggedPlaceData);

    #[test]
    fn setting_groups_store_arbitrary_non_copy_data() {
        let mut context = Context::new();
        context.set_setting_alpha(TaggedPlace::School, 0.5);
        context.set_setting_alpha(TaggedPlace::Workplace, 0.5);

        let north = context.create_setting_group(
            TaggedPlace::School,
            TaggedPlaceData {
                label: "North High".into(),
            },
        );
        let office = context.create_setting_group(
            TaggedPlace::Workplace,
            TaggedPlaceData { label: "HQ".into() },
        );

        assert_eq!(context.setting_group_data(north).label, "North High");
        assert_eq!(context.setting_group_data(office).label, "HQ");
        assert_eq!(context.setting_groups(TaggedPlace::School), vec![north]);
        assert_eq!(context.setting_groups(TaggedPlace::Workplace), vec![office]);
    }

    #[test]
    fn assigned_setting_groups_and_member_activity() {
        let (mut context, people) = context_with(2);
        let person = people[0];
        let bystander = people[1];
        let home_a = context.create_setting_group(HOME, ());
        let work_a = context.create_setting_group(WORK, ());
        let work_b = context.create_setting_group(WORK, ());
        let pop_community = context.create_population_setting_group(COMMUNITY, ());

        context.add_setting_member(home_a, person);
        context.add_setting_member_weighted(work_a, person, 2.0);
        context.add_setting_member_weighted(work_b, person, 1.0);

        assert_eq!(context.assigned_setting_groups(person, HOME), vec![home_a]);
        assert_eq!(
            context.assigned_setting_groups(person, WORK),
            vec![work_a, work_b]
        );
        assert_eq!(
            context.assigned_setting_groups(person, COMMUNITY),
            vec![pop_community]
        );
        assert!(context.is_setting_member_active(home_a, person));
        assert!(context.is_setting_member_active(work_a, person));
        assert!(context.is_setting_member_active(work_b, person));
        assert!(context.is_setting_member_active(pop_community, person));
        assert!(!context.is_setting_member_active(home_a, bystander));

        // Deactivating a list member hides it from active queries while keeping it assigned.
        context.set_setting_member_active(work_a, person, false);
        assert!(!context.is_setting_member_active(work_a, person));
        assert_eq!(context.setting_groups_of(person, WORK), vec![work_b]);
        assert_eq!(
            context.assigned_setting_groups(person, WORK),
            vec![work_a, work_b]
        );

        // Closing a group marks members inactive while preserving assignment.
        context.set_setting_group_active(home_a, false);
        assert!(!context.is_setting_member_active(home_a, person));
        assert_eq!(context.setting_group(person, HOME), None);
        assert_eq!(context.assigned_setting_groups(person, HOME), vec![home_a]);

        context.set_setting_group_active(pop_community, false);
        assert!(!context.is_setting_member_active(pop_community, person));
        assert_eq!(context.setting_group(person, COMMUNITY), None);
        assert_eq!(
            context.assigned_setting_groups(person, COMMUNITY),
            vec![pop_community]
        );

        // Reopening and reactivating restores activity.
        context.set_setting_group_active(home_a, true);
        context.set_setting_member_active(work_a, person, true);
        assert!(context.is_setting_member_active(home_a, person));
        assert!(context.is_setting_member_active(work_a, person));

        // Removing a member clears both active and assigned status.
        assert!(context.remove_setting_member(work_b, person));
        assert!(!context.is_setting_member_active(work_b, person));
        assert_eq!(context.assigned_setting_groups(person, WORK), vec![work_a]);
    }
}
