use std::cell::{Cell, RefCell};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use smallvec::SmallVec;

use super::ext::SettingsExt;
use super::itinerary::{Itinerary, ItineraryAssignment, UnsubscribeFn};
use super::{SettingKind, MAX_SETTINGS};
use crate::core_epi::itinerary_modifier::{apply_itinerary_modifiers, ItineraryModifierEntry};
use crate::data_structures::entity_map::EntityMap;
use crate::entity::EntityId;
use crate::{Context, ContextEntitiesExt, HashMap};

/// `(n - 1)^alpha` for a group of `n`; 0 for an empty group or a person
/// alone, whatever `alpha`. The common exponents skip the `powf`.
#[inline]
fn density_multiplier(alpha: f64, n: usize) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    let others = (n - 1) as f64;
    if alpha == 0.0 {
        1.0
    } else if alpha == 1.0 {
        others
    } else if alpha == 0.5 {
        others.sqrt()
    } else {
        others.powf(alpha)
    }
}

/// Unconditional upper bound on `(P_g - pi_i) * P_g^(alpha - 1)` across any
/// itineraries and weights for a group of up to `n` members.
#[inline]
fn max_bound_for_size(alpha: f64, n: usize) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    if alpha <= 1.0 {
        density_multiplier(alpha, n)
    } else {
        (n - 1) as f64 * (n as f64).powf(alpha - 1.0)
    }
}

/// `total^(alpha - 1)` for generalized proportional mixing, skipping `powf`
/// for the common exponents 0, 0.5, and 1.
#[inline]
fn scale_for_effective_size(alpha: f64, total: f64) -> f64 {
    if total <= 0.0 {
        return 0.0;
    }
    if alpha == 1.0 {
        1.0
    } else if alpha == 0.0 {
        1.0 / total
    } else if alpha == 0.5 {
        1.0 / total.sqrt()
    } else {
        total.powf(alpha - 1.0)
    }
}

pub(super) fn assert_valid_alpha(name: &str, alpha: f64) {
    assert!(
        alpha.is_finite() && alpha >= 0.0,
        "alpha for setting {name} must be finite and non-negative, got {alpha}"
    );
}

/// Position of a member explicitly deactivated via `set_setting_member_active`.
pub(super) const INACTIVE: u32 = u32::MAX;
/// Group of a person who never had one of that kind.
pub(super) const NO_GROUP: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(super) struct Member {
    pub(super) group: u32,
    pub(super) position: u32,
}

impl Member {
    const NONE: Self = Self {
        group: NO_GROUP,
        position: INACTIVE,
    };

    #[inline]
    fn is_active(self) -> bool {
        self.position < INACTIVE
    }
}

#[derive(Clone, Copy)]
pub(super) struct ExtraMember {
    pub(super) kind: u8,
    pub(super) weight: f64,
    pub(super) member: Member,
}

#[derive(Clone, Copy)]
struct PersonTransition {
    time: f64,
    person: u32,
}

impl PartialEq for PersonTransition {
    fn eq(&self, other: &Self) -> bool {
        self.time.to_bits() == other.time.to_bits() && self.person == other.person
    }
}

impl Eq for PersonTransition {}

impl PartialOrd for PersonTransition {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PersonTransition {
    fn cmp(&self, other: &Self) -> Ordering {
        self.time
            .total_cmp(&other.time)
            .then_with(|| self.person.cmp(&other.person))
    }
}

/// Cached effective participation summary for one group under generalized
/// proportional mixing: `c_{i -> j} = lambda_0 * pi_i * pi_j * P_g^(alpha - 1)`.
#[derive(Clone, Copy)]
pub(super) struct Participation {
    /// Effective present size `P_g = sum_{m in g} pi_{m, g}`.
    pub(super) total: f64,
    /// Precomputed `P_g^(alpha - 1)`.
    pub(super) scale: f64,
    /// Upper bound on `max_{m in g} pi_{m, g}` for O(1) rejection sampling.
    pub(super) max_share: f64,
    /// Number of active members with positive share (`>= 2` needed for contacts).
    pub(super) participants: u32,
    /// Number of incremental deltas applied since last full computation.
    pub(super) deltas: u32,
    /// True if all active participants share the exact same participation weight.
    pub(super) uniform: bool,
}

impl Participation {
    const EMPTY: Self = Self {
        total: 0.0,
        scale: 0.0,
        max_share: 0.0,
        participants: 0,
        deltas: 0,
        uniform: true,
    };
}

pub(super) struct Kind {
    pub(super) name: String,
    /// `None` for a declared kind until its alpha is set, which has to
    /// happen before its first group.
    pub(super) alpha: Option<f64>,
    /// A group everyone is in without an entry in `memberships`.
    pub(super) population_group: Option<u32>,
    /// Distinct people with at least one list group of this kind, who are
    /// therefore not in the population group.
    pub(super) in_list_groups: usize,
    /// Entity count when this kind's population group was last cached.
    pub(super) cached_population: Cell<usize>,
}

pub(super) struct Group<D> {
    pub(super) kind: u8,
    /// Whether this group is open. When `false`, its current multiplier is 0
    /// and sampling skips it, while its member list and `max_size` remain
    /// intact so reopening requires no reforecast.
    pub(super) active: bool,
    /// Active member indices, inline for the small groups most households are.
    pub(super) members: SmallVec<[u32; 4]>,
    /// Total people assigned to this group (active or inactive).
    pub(super) assigned: u32,
    /// Largest `assigned` count the group has ever had.
    pub(super) max_size: u32,
    /// Lazily computed participation summary for full contact symmetry.
    pub(super) participation: Cell<Option<Participation>>,
    pub(super) data: D,
}

impl<D> Group<D> {
    pub(super) fn invalidate_cache(&mut self) {
        self.participation.set(None);
    }

    pub(super) fn record_assigned(&mut self) {
        self.assigned = self
            .assigned
            .checked_add(1)
            .expect("too many group members");
        if self.assigned > self.max_size {
            self.max_size = self.assigned;
        }
    }
}

type ShareList = SmallVec<[(u32, f64); 4]>;

/// Storage for one setting type; defined per type by
/// [`define_settings!`](crate::define_settings).
pub struct SettingsStore<S: SettingKind> {
    pub(super) kinds: Vec<Kind>,
    /// Primary `Member` per person per kind, person-major with stride
    /// `kinds.len()`, so an attempt's lookups across kinds share a cache line.
    memberships: Vec<Member>,
    /// Non-default (`!= 1.0`) weights for primary memberships, kept sparse so
    /// `Member` stays 8 bytes on the hot path.
    primary_weights: HashMap<(u32, u8), f64>,
    /// Additional groups beyond the first for people belonging to multiple
    /// groups of the same kind (for example, a supply teacher at two schools).
    pub(super) extra_memberships: EntityMap<S::Entity, SmallVec<[ExtraMember; 2]>>,
    pub(super) groups: Vec<Group<S::Data>>,
    /// Number of currently closed groups; 0 skips per-group `active` checks on
    /// the hot path.
    pub(super) closed_groups: usize,
    /// Whether any group has cached a `Participation` summary; `false` skips
    /// incremental share snapshotting during bulk population setup.
    pub(super) any_participation_cached: Cell<bool>,
    /// Simulation time at which cached `Participation` summaries are valid.
    pub(super) cache_time: Cell<f64>,
    pub(super) assignment: Option<ItineraryAssignment<S>>,
    /// Unsubscribes the previous `by_property` synchronous hook when replaced.
    pub(super) unsubscribe_assignment: Option<UnsubscribeFn>,
    /// Composable per-person itinerary modifiers.
    pub(super) person_modifiers: EntityMap<S::Entity, SmallVec<[ItineraryModifierEntry<S>; 1]>>,
    /// Composable population itinerary policies.
    pub(super) policies: Vec<ItineraryModifierEntry<S>>,
    /// Monotone generation counter for itinerary modifier and policy installs.
    pub(super) modifier_set_count: u32,
    /// Pre-mutation share snapshot captured during `set_property` Phase 1 and
    /// consumed once in Phase 3 so multiple hooks on the same property (or its
    /// derived properties) apply a single exact delta.
    pending_property_snapshot: RefCell<Option<(EntityId<S::Entity>, ShareList)>>,
    /// Earliest future clock-time boundary across installed itinerary policies.
    next_policy_transition: Cell<f64>,
    /// Earliest future clock-time boundary across per-person itinerary modifiers.
    next_person_transition: Cell<f64>,
    /// Lazy min-heap of per-person clock-time window boundaries (schedules no plans).
    person_transitions: RefCell<BinaryHeap<Reverse<PersonTransition>>>,
}

impl<S: SettingKind> Default for SettingsStore<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: SettingKind> SettingsStore<S> {
    #[doc(hidden)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            kinds: Vec::new(),
            memberships: Vec::new(),
            primary_weights: HashMap::default(),
            extra_memberships: EntityMap::new(),
            groups: Vec::new(),
            closed_groups: 0,
            any_participation_cached: Cell::new(false),
            cache_time: Cell::new(f64::NEG_INFINITY),
            assignment: None,
            unsubscribe_assignment: None,
            person_modifiers: EntityMap::new(),
            policies: Vec::new(),
            modifier_set_count: 0,
            pending_property_snapshot: RefCell::new(None),
            next_policy_transition: Cell::new(f64::INFINITY),
            next_person_transition: Cell::new(f64::INFINITY),
            person_transitions: RefCell::new(BinaryHeap::new()),
        }
    }

    pub(super) fn invalidate_all_participation(&self) {
        if self.any_participation_cached.get() {
            for group in &self.groups {
                group.participation.set(None);
            }
            self.any_participation_cached.set(false);
        }
    }

    pub(super) fn refresh_policy_transition(&self, now: f64) {
        let next = self
            .policies
            .iter()
            .filter_map(|entry| entry.next_transition_after(now))
            .reduce(f64::min)
            .unwrap_or(f64::INFINITY);
        self.next_policy_transition.set(next);
    }

    pub(super) fn schedule_person_transitions(
        &self,
        person: EntityId<S::Entity>,
        times: [Option<f64>; 2],
        now: f64,
    ) {
        let mut heap = self.person_transitions.borrow_mut();
        let person_idx = u32::try_from(person.0).expect("too many people");
        for time in times.into_iter().flatten() {
            if time > now {
                heap.push(Reverse(PersonTransition {
                    time,
                    person: person_idx,
                }));
            }
        }
        let next = heap
            .peek()
            .map_or(f64::INFINITY, |Reverse(event)| event.time);
        self.next_person_transition.set(next);
    }

    #[inline]
    pub(super) fn sync_time_transitions(&self, context: &Context) {
        let now = context.get_current_time();
        if now < self.next_policy_transition.get() && now < self.next_person_transition.get() {
            return;
        }
        self.sync_time_transitions_slow(context, now);
    }

    fn sync_time_transitions_slow(&self, context: &Context, now: f64) {
        if now >= self.next_policy_transition.get() {
            self.refresh_policy_transition(now);
            self.invalidate_all_participation();
            let mut heap = self.person_transitions.borrow_mut();
            while heap.peek().is_some_and(|Reverse(event)| event.time <= now) {
                heap.pop();
            }
            let next = heap
                .peek()
                .map_or(f64::INFINITY, |Reverse(event)| event.time);
            self.next_person_transition.set(next);
            return;
        }
        if now >= self.next_person_transition.get() {
            let mut transitioned: SmallVec<[u32; 8]> = SmallVec::new();
            {
                let mut heap = self.person_transitions.borrow_mut();
                while let Some(&Reverse(event)) = heap.peek() {
                    if event.time > now {
                        break;
                    }
                    heap.pop();
                    if !transitioned.contains(&event.person) {
                        transitioned.push(event.person);
                    }
                }
                let next = heap
                    .peek()
                    .map_or(f64::INFINITY, |Reverse(event)| event.time);
                self.next_person_transition.set(next);
            }
            if !self.any_participation_cached.get() {
                return;
            }
            let prev_time = self.cache_time.get();
            let population = context.get_entity_count::<S::Entity>();
            for person_idx in transitioned {
                let person = EntityId::new(person_idx as usize);
                let before = self.active_shares_at(context, person, prev_time);
                let after = self.active_shares_at(context, person, now);
                self.apply_share_deltas(population, &before, &after);
            }
            self.cache_time.set(now);
        }
    }

    #[inline]
    fn is_group_open(&self, index: u32) -> bool {
        self.closed_groups == 0 || self.group(index).active
    }

    #[inline]
    fn primary_weight(&self, person: EntityId<S::Entity>, setting: S) -> f64 {
        if self.primary_weights.is_empty() {
            1.0
        } else {
            self.primary_weights
                .get(&(person.0 as u32, setting.index() as u8))
                .copied()
                .unwrap_or(1.0)
        }
    }

    pub(super) fn set_primary_weight(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        weight: f64,
    ) {
        let key = (person.0 as u32, setting.index() as u8);
        if (weight - 1.0).abs() == 0.0 {
            self.primary_weights.remove(&key);
        } else {
            self.primary_weights.insert(key, weight);
        }
    }

    pub(super) fn group(&self, index: u32) -> &Group<S::Data> {
        &self.groups[index as usize]
    }

    pub(super) fn group_mut(&mut self, index: u32) -> &mut Group<S::Data> {
        &mut self.groups[index as usize]
    }

    /// A store holding the kinds declared in `define_settings!`, in order,
    /// with no alpha yet.
    #[doc(hidden)]
    #[must_use]
    pub fn with_kinds(names: &[&str]) -> Self {
        let mut store = Self::new();
        for name in names {
            store.add_kind((*name).to_string(), None);
        }
        store
    }

    /// Add a kind, widening every person's membership records by one.
    pub(super) fn add_kind(&mut self, name: String, alpha: Option<f64>) -> S {
        assert!(
            self.kinds.len() < MAX_SETTINGS,
            "at most {MAX_SETTINGS} setting kinds are supported"
        );
        assert!(
            self.kinds.iter().all(|kind| kind.name != name),
            "setting kind {name} already exists"
        );
        let old_stride = self.kinds.len();
        if !self.memberships.is_empty() {
            let mut widened =
                Vec::with_capacity(self.memberships.len() / old_stride * (old_stride + 1));
            for person in self.memberships.chunks(old_stride) {
                widened.extend_from_slice(person);
                widened.push(Member::NONE);
            }
            self.memberships = widened;
        }
        self.kinds.push(Kind {
            name,
            alpha,
            population_group: None,
            in_list_groups: 0,
            cached_population: Cell::new(0),
        });
        S::from_index(old_stride)
    }

    /// The alpha of a kind that has groups.
    pub(super) fn alpha(&self, setting: S) -> f64 {
        self.kinds[setting.index()]
            .alpha
            .expect("a setting kind with groups has an alpha")
    }

    pub(super) fn is_population_group(&self, setting: S, group: u32) -> bool {
        self.kinds[setting.index()].population_group == Some(group)
    }

    /// Size of the population group of `setting` among `population` people:
    /// everyone without a list group of that kind.
    pub(super) fn population_group_size(&self, setting: S, population: usize) -> usize {
        population - self.kinds[setting.index()].in_list_groups
    }

    /// `person`'s membership record of `setting`; `Member::NONE` if they never
    /// had a group of it.
    pub(super) fn member(&self, person: EntityId<S::Entity>, setting: S) -> Member {
        debug_assert!(setting.index() < self.kinds.len(), "unknown setting kind");
        self.memberships
            .get(person.0 * self.kinds.len() + setting.index())
            .copied()
            .unwrap_or(Member::NONE)
    }

    pub(super) fn member_mut(&mut self, person: EntityId<S::Entity>, setting: S) -> &mut Member {
        let stride = self.kinds.len();
        debug_assert!(setting.index() < stride, "unknown setting kind");
        let index = person.0 * stride + setting.index();
        if index >= self.memberships.len() {
            self.memberships
                .resize((person.0 + 1) * stride, Member::NONE);
        }
        &mut self.memberships[index]
    }

    /// Every assigned group `person` is in for `setting` (active or inactive,
    /// open or closed).
    pub(super) fn assigned_groups_of(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> SmallVec<[u32; 2]> {
        let mut result = SmallVec::new();
        let primary = self.member(person, setting);
        if primary.group == NO_GROUP {
            if let Some(pop) = self.kinds[setting.index()].population_group {
                result.push(pop);
            }
            return result;
        }
        result.push(primary.group);
        if !self.extra_memberships.is_empty() {
            let kind_idx = setting.index() as u8;
            if let Some(extras) = self.extra_memberships.get(person) {
                for extra in extras {
                    if extra.kind == kind_idx {
                        result.push(extra.member.group);
                    }
                }
            }
        }
        result
    }

    /// Whether `group_idx` is open and `person` is currently an active member.
    pub(super) fn is_member_active(&self, group_idx: u32, person: EntityId<S::Entity>) -> bool {
        let record = self.group(group_idx);
        if !record.active {
            return false;
        }
        let setting = S::from_index(usize::from(record.kind));
        let primary = self.member(person, setting);
        if self.is_population_group(setting, group_idx) {
            return primary.group == NO_GROUP;
        }
        if primary.group == group_idx {
            return primary.is_active();
        }
        if !self.extra_memberships.is_empty() {
            let kind_idx = setting.index() as u8;
            if let Some(extras) = self.extra_memberships.get(person) {
                return extras.iter().any(|extra| {
                    extra.kind == kind_idx
                        && extra.member.group == group_idx
                        && extra.member.is_active()
                });
            }
        }
        false
    }

    /// First active open group `person` is in for `setting`, if any.
    pub(super) fn first_active_group_of(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Option<u32> {
        let primary = self.member(person, setting);
        if primary.group == NO_GROUP {
            return self.kinds[setting.index()]
                .population_group
                .filter(|&pop| self.is_group_open(pop));
        }
        if primary.is_active() && self.is_group_open(primary.group) {
            return Some(primary.group);
        }
        if !self.extra_memberships.is_empty() {
            let kind_idx = setting.index() as u8;
            if let Some(extras) = self.extra_memberships.get(person) {
                for extra in extras {
                    if extra.kind == kind_idx
                        && extra.member.is_active()
                        && self.is_group_open(extra.member.group)
                    {
                        return Some(extra.member.group);
                    }
                }
            }
        }
        None
    }

    /// Active open `(group_index, weight)` pairs for `person` in `setting`.
    pub(super) fn active_groups_of(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> SmallVec<[(u32, f64); 2]> {
        let mut result = SmallVec::new();
        let primary = self.member(person, setting);
        if primary.group == NO_GROUP {
            if let Some(pop) = self.kinds[setting.index()].population_group {
                if self.is_group_open(pop) {
                    result.push((pop, 1.0));
                }
            }
            return result;
        }
        if primary.is_active() && self.is_group_open(primary.group) {
            result.push((primary.group, self.primary_weight(person, setting)));
        }
        if !self.extra_memberships.is_empty() {
            let kind_idx = setting.index() as u8;
            if let Some(extras) = self.extra_memberships.get(person) {
                for extra in extras {
                    if extra.kind == kind_idx
                        && extra.member.is_active()
                        && self.is_group_open(extra.member.group)
                    {
                        result.push((extra.member.group, extra.weight));
                    }
                }
            }
        }
        result
    }

    /// Active open `(group_idx, effective_share)` pairs for `person` under
    /// `itinerary` (normalized so shares sum to 1.0 across open kinds).
    fn active_shares_with_itinerary(
        &self,
        person: EntityId<S::Entity>,
        itinerary: Itinerary<S>,
    ) -> SmallVec<[(u32, f64); 4]> {
        let mut result: SmallVec<[(u32, f64); 4]> = SmallVec::new();
        let mut ratio_sum = 0.0;
        if self.extra_memberships.is_empty() || self.extra_memberships.get(person).is_none() {
            for (setting, ratio) in itinerary.entries() {
                if let Some(group) = self.first_active_group_of(person, setting) {
                    result.push((group, ratio));
                    ratio_sum += ratio;
                }
            }
        } else {
            for (setting, ratio) in itinerary.entries() {
                let groups = self.active_groups_of(person, setting);
                if groups.is_empty() {
                    continue;
                }
                ratio_sum += ratio;
                if groups.len() == 1 {
                    result.push((groups[0].0, ratio));
                } else {
                    let weight_sum: f64 = groups.iter().map(|&(_, weight)| weight).sum();
                    for (group, weight) in groups {
                        result.push((group, ratio * (weight / weight_sum)));
                    }
                }
            }
        }
        if ratio_sum > 0.0 && (ratio_sum - 1.0).abs() > 1e-12 {
            for (_, share) in &mut result {
                *share /= ratio_sum;
            }
        }
        result
    }

    pub(super) fn active_shares_at(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        time: f64,
    ) -> SmallVec<[(u32, f64); 4]> {
        let Some(itinerary) = self.itinerary_at(context, person, time) else {
            return SmallVec::new();
        };
        self.active_shares_with_itinerary(person, itinerary)
    }

    pub(super) fn active_shares(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
    ) -> SmallVec<[(u32, f64); 4]> {
        self.active_shares_at(context, person, context.get_current_time())
    }

    /// `person`'s effective normalized time share `pi_{person, group}` in
    /// `group_idx` (of `setting`), or `0.0` if inactive, closed, or no itinerary.
    #[inline]
    pub(super) fn person_share_in_group(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
    ) -> f64 {
        if !self.is_group_open(group_idx) {
            return 0.0;
        }
        let Some(itinerary) = self.itinerary(context, person) else {
            return 0.0;
        };
        let kind_ratio = itinerary.ratio(setting);
        if kind_ratio <= 0.0 {
            return 0.0;
        }
        let single_group =
            self.extra_memberships.is_empty() || self.extra_memberships.get(person).is_none();
        let within_share = if single_group {
            if self.first_active_group_of(person, setting) != Some(group_idx) {
                return 0.0;
            }
            1.0
        } else {
            let groups = self.active_groups_of(person, setting);
            let mut my_weight = 0.0;
            let mut weight_sum = 0.0;
            for &(member_group, weight) in &groups {
                weight_sum += weight;
                if member_group == group_idx {
                    my_weight = weight;
                }
            }
            if my_weight <= 0.0 {
                return 0.0;
            }
            my_weight / weight_sum
        };
        let mut ratio_sum = 0.0;
        for (kind, ratio) in itinerary.entries() {
            if kind == setting || self.first_active_group_of(person, kind).is_some() {
                ratio_sum += ratio;
            }
        }
        if ratio_sum > 0.0 {
            (kind_ratio / ratio_sum) * within_share
        } else {
            0.0
        }
    }

    /// Cached participation summary for `group_idx`, computing lazily once on
    /// first read and keeping it fresh under incremental O(1) deltas.
    pub(super) fn group_participation(
        &self,
        context: &Context,
        setting: S,
        group_idx: u32,
    ) -> Participation {
        self.sync_time_transitions(context);
        let record = self.group(group_idx);
        if !record.active {
            return Participation::EMPTY;
        }
        let is_population = self.is_population_group(setting, group_idx);
        if let Some(cached) = record.participation.get() {
            if !is_population
                || self.kinds[setting.index()].cached_population.get()
                    == context.get_entity_count::<S::Entity>()
            {
                return cached;
            }
        }
        if self.assignment.is_none() && self.policies.is_empty() && self.person_modifiers.is_empty()
        {
            return Participation::EMPTY;
        }
        let mut total = 0.0;
        let mut min_share = f64::INFINITY;
        let mut max_share = 0.0_f64;
        let mut participants = 0u32;
        if is_population {
            let pop = context.get_entity_count::<S::Entity>();
            for person in context.get_entity_iterator::<S::Entity>() {
                if self.member(person, setting).group == NO_GROUP {
                    let share = self.person_share_in_group(context, person, setting, group_idx);
                    if share > 0.0 {
                        total += share;
                        min_share = min_share.min(share);
                        max_share = max_share.max(share);
                        participants += 1;
                    }
                }
            }
            self.kinds[setting.index()].cached_population.set(pop);
        } else {
            for &member_idx in &record.members {
                let person = EntityId::new(member_idx as usize);
                let share = self.person_share_in_group(context, person, setting, group_idx);
                if share > 0.0 {
                    total += share;
                    min_share = min_share.min(share);
                    max_share = max_share.max(share);
                    participants += 1;
                }
            }
        }
        let alpha = self.alpha(setting);
        let summary = Participation {
            total,
            scale: scale_for_effective_size(alpha, total),
            max_share,
            participants,
            deltas: 0,
            uniform: participants <= 1 || (max_share - min_share) <= 1e-12,
        };
        record.participation.set(Some(summary));
        if !self.any_participation_cached.get() {
            self.any_participation_cached.set(true);
            self.cache_time.set(context.get_current_time());
        }
        summary
    }

    fn apply_share_delta(&self, group_idx: u32, population: usize, old_share: f64, new_share: f64) {
        if (new_share - old_share).abs() == 0.0 {
            return;
        }
        let record = self.group(group_idx);
        let Some(mut participation) = record.participation.get() else {
            return;
        };
        let setting = S::from_index(usize::from(record.kind));
        let is_population = self.is_population_group(setting, group_idx);
        let alpha = self.alpha(setting);
        if !is_population && record.members.len() <= 16 {
            record.participation.set(None);
            return;
        }
        if is_population && self.kinds[setting.index()].cached_population.get() != population {
            record.participation.set(None);
            return;
        }
        let active_size = if is_population {
            self.population_group_size(setting, population)
        } else {
            record.members.len()
        };
        participation.deltas = participation.deltas.saturating_add(1);
        let refresh_threshold = u32::try_from(active_size).unwrap_or(u32::MAX).max(64);
        if participation.deltas >= refresh_threshold {
            record.participation.set(None);
            return;
        }
        participation.total = (participation.total + (new_share - old_share)).max(0.0);
        if old_share == 0.0 && new_share > 0.0 {
            participation.participants += 1;
        } else if old_share > 0.0 && new_share == 0.0 {
            participation.participants = participation.participants.saturating_sub(1);
        }
        if participation.participants == 0 || participation.total <= 1e-9 {
            record.participation.set(None);
            return;
        }
        if new_share > 0.0 {
            if participation.participants == 1 {
                participation.total = new_share;
                participation.max_share = new_share;
                participation.uniform = true;
            } else {
                if (new_share - participation.max_share).abs() > 1e-12 {
                    participation.uniform = false;
                }
                if new_share > participation.max_share {
                    participation.max_share = new_share;
                }
            }
        }
        participation.scale = scale_for_effective_size(alpha, participation.total);
        record.participation.set(Some(participation));
    }

    pub(super) fn apply_share_deltas(
        &self,
        population: usize,
        before: &[(u32, f64)],
        after: &[(u32, f64)],
    ) {
        for &(group_idx, old_share) in before {
            let new_share = after
                .iter()
                .find(|&&(group, _)| group == group_idx)
                .map_or(0.0, |&(_, share)| share);
            self.apply_share_delta(group_idx, population, old_share, new_share);
        }
        for &(group_idx, new_share) in after {
            if !before.iter().any(|&(group, _)| group == group_idx) {
                self.apply_share_delta(group_idx, population, 0.0, new_share);
            }
        }
    }

    /// Exact multiplier `(P_g - pi_i) * P_g^(alpha - 1)` for a member with
    /// share `my_share` in `group_idx`.
    #[inline]
    pub(super) fn member_multiplier_from_participation(
        participation: Participation,
        my_share: f64,
    ) -> f64 {
        if participation.participants <= 1 || my_share <= 0.0 {
            return 0.0;
        }
        let others = (participation.total - my_share).max(0.0);
        if others <= 1e-12 {
            0.0
        } else {
            others * participation.scale
        }
    }

    pub(super) fn group_largest_multiplier(
        &self,
        group: u32,
        setting: S,
        population: usize,
    ) -> f64 {
        let size = if self.is_population_group(setting, group) {
            self.population_group_size(setting, population)
        } else {
            self.group(group).max_size as usize
        };
        max_bound_for_size(self.alpha(setting), size)
    }

    fn itinerary_at(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        time: f64,
    ) -> Option<Itinerary<S>> {
        let base = self
            .assignment
            .as_ref()
            .map(|assignment| assignment.resolve(context, person));
        let personal = if self.person_modifiers.is_empty() {
            &[][..]
        } else {
            self.person_modifiers
                .get(person)
                .map_or(&[][..], SmallVec::as_slice)
        };
        if self.policies.is_empty() && personal.is_empty() {
            return base;
        }
        apply_itinerary_modifiers(context, person, time, base, &self.policies, personal)
    }

    #[inline]
    pub(super) fn itinerary(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
    ) -> Option<Itinerary<S>> {
        self.itinerary_at(context, person, context.get_current_time())
    }

    fn find_member_mut(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
    ) -> Option<&mut Member> {
        let stride = self.kinds.len();
        let index = person.0 * stride + setting.index();
        if let Some(primary) = self.memberships.get_mut(index) {
            if primary.group == group_idx {
                return Some(primary);
            }
        }
        if !self.extra_memberships.is_empty() {
            if let Some(extras) = self.extra_memberships.get_mut(person) {
                if let Some(extra) = extras
                    .iter_mut()
                    .find(|extra| extra.member.group == group_idx)
                {
                    return Some(&mut extra.member);
                }
            }
        }
        None
    }

    fn update_member_position(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
        position: u32,
    ) {
        let member = self
            .find_member_mut(person, setting, group_idx)
            .expect("active group member missing membership record");
        member.position = position;
    }

    pub(super) fn activate_in_group(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
    ) {
        let Some(&member) = self.find_member_mut(person, setting, group_idx).as_deref() else {
            return;
        };
        if member.is_active() {
            return;
        }
        let target = self.group_mut(group_idx);
        let position = u32::try_from(target.members.len()).expect("setting group too large");
        target
            .members
            .push(u32::try_from(person.0).expect("too many people"));
        self.update_member_position(person, setting, group_idx, position);
    }

    /// Remove `person` from `group_idx`'s active `members` list without
    /// forgetting their membership record.
    pub(super) fn deactivate_in_group(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
    ) {
        let Some(member) = self.find_member_mut(person, setting, group_idx) else {
            return;
        };
        let pos = member.position;
        member.position = INACTIVE;
        if pos == INACTIVE {
            return;
        }
        let group = self.group_mut(group_idx);
        group.members.swap_remove(pos as usize);
        let moved = group.members.get(pos as usize).copied();
        if let Some(moved) = moved {
            self.update_member_position(EntityId::new(moved as usize), setting, group_idx, pos);
        }
    }

    /// Remove `person` completely from `group_idx` (forgetting the membership).
    pub(super) fn remove_list_membership(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        group_idx: u32,
    ) -> bool {
        let primary = self.member(person, setting);
        if primary.group == group_idx {
            self.deactivate_in_group(person, setting, group_idx);
            self.group_mut(group_idx).assigned -= 1;
            let kind_idx = setting.index() as u8;
            // Promote an extra membership of the same kind into the primary slot if one exists.
            let promoted = if !self.extra_memberships.is_empty() {
                if let Some(extras) = self.extra_memberships.get_mut(person) {
                    let pos = extras.iter().position(|e| e.kind == kind_idx);
                    let item = pos.map(|i| extras.swap_remove(i));
                    if extras.is_empty() {
                        let _ = self.extra_memberships.remove(person);
                    }
                    item
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(next_primary) = promoted {
                *self.member_mut(person, setting) = next_primary.member;
                self.set_primary_weight(person, setting, next_primary.weight);
            } else {
                *self.member_mut(person, setting) = Member::NONE;
                self.set_primary_weight(person, setting, 1.0);
                self.kinds[setting.index()].in_list_groups -= 1;
            }
            return true;
        }
        if !self.extra_memberships.is_empty() {
            let found = self
                .extra_memberships
                .get(person)
                .is_some_and(|extras| extras.iter().any(|e| e.member.group == group_idx));
            if found {
                self.deactivate_in_group(person, setting, group_idx);
                self.group_mut(group_idx).assigned -= 1;
                if let Some(extras) = self.extra_memberships.get_mut(person) {
                    if let Some(pos) = extras.iter().position(|e| e.member.group == group_idx) {
                        extras.swap_remove(pos);
                    }
                    if extras.is_empty() {
                        let _ = self.extra_memberships.remove(person);
                    }
                }
                return true;
            }
        }
        false
    }
}

pub(in crate::core_epi) fn before_itinerary_property_change<S: SettingKind>(
    context: &Context,
    person: EntityId<S::Entity>,
) {
    let store = S::store(context);
    if store.pending_property_snapshot.borrow().is_some() {
        return;
    }
    store.sync_time_transitions(context);
    if !store.any_participation_cached.get() {
        return;
    }
    let now = context.get_current_time();
    let before = store.active_shares_at(context, person, now);
    *store.pending_property_snapshot.borrow_mut() = Some((person, before));
}

pub(in crate::core_epi) fn after_itinerary_property_change<S: SettingKind>(
    context: &Context,
    person: EntityId<S::Entity>,
) {
    let store = S::store(context);
    let Some((snap_person, before)) = store.pending_property_snapshot.borrow_mut().take() else {
        return;
    };
    debug_assert_eq!(snap_person, person);
    let now = context.get_current_time();
    let after = store.active_shares_at(context, person, now);
    let population = context.get_entity_count::<S::Entity>();
    store.apply_share_deltas(population, &before, &after);
    store.cache_time.set(now);
}

/// Run a mutation on `person`'s setting state and apply O(1) incremental
/// participation deltas across all affected groups when caches are active.
pub(super) fn with_person_share_deltas<S: SettingKind, C: SettingsExt, R>(
    context: &mut C,
    person: EntityId<S::Entity>,
    mutate: impl FnOnce(&mut SettingsStore<S>) -> R,
) -> R {
    S::store(context).sync_time_transitions(context.as_ref());
    let track_deltas = S::store(context).any_participation_cached.get();
    let now = context.get_current_time();
    let before = if track_deltas {
        S::store(context).active_shares_at(context.as_ref(), person, now)
    } else {
        SmallVec::new()
    };
    let population = if track_deltas {
        context.get_entity_count::<S::Entity>()
    } else {
        0
    };
    let result = mutate(S::store_mut(context));
    if track_deltas {
        let store = S::store(context);
        let after = store.active_shares_at(context.as_ref(), person, now);
        store.apply_share_deltas(population, &before, &after);
        store.cache_time.set(now);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::scale_for_effective_size;
    use crate::core_epi::settings::itinerary::Assign;
    use crate::core_epi::settings::sampling::sample_setting_by_rate;
    use crate::core_epi::settings::test_support::*;
    use crate::core_epi::settings::{
        Itinerary, ItineraryAssignment, SettingGroupId, SettingKind, SettingsExt,
    };
    use crate::core_epi::ItineraryModifier;
    use crate::prelude::*;

    #[test]
    fn multiplier_follows_alpha() {
        let (mut context, people) = context_with(4);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(community));
        assert_eq!(context.setting_group_size(community), 4);
        // With everyone at share 1.0 in one setting, P_g = 4 and
        // (P_g - 1) * P_g^(alpha - 1) = 3 * 4^(alpha - 1).
        for (setting, expected) in [(HOME, 3.0), (WORK, 1.5), (COMMUNITY, 0.75)] {
            context.set_itinerary_assignment(Itinerary::new([(setting, 1.0)]));
            assert!(
                (context.current_setting_multiplier::<Setting>(people[0]) - expected).abs() < 1e-12
            );
            // The bound covers every kind, whatever the itinerary.
            assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 3.0);
        }
    }

    #[test]
    fn current_multiplier_is_the_itinerary_weighted_average() {
        let (mut context, people) = context_with(3);
        home_for_all(&mut context, &people);
        context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.25), (COMMUNITY, 0.75)]));
        // Home (alpha = 1): P = 0.75, M = 0.5 -> 0.25 * 0.5 = 0.125.
        // Community (alpha = 0): P = 2.25, M = 1.5 / 2.25 = 2/3 -> 0.75 * 2/3 = 0.5.
        assert!((context.current_setting_multiplier::<Setting>(people[0]) - 0.625).abs() < 1e-12);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
    }

    #[test]
    fn no_group_means_no_contacts() {
        let (mut context, people) = context_with(2);
        let home = context.create_setting_group(HOME, ());
        context.add_setting_member(home, people[0]);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[1]),
            0.0
        );
        assert_eq!(context.sample_setting::<Setting>(people[1]), None);
        assert_eq!(context.setting_group(people[1], HOME), None);
        // Alone in the group.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            0.0
        );
        assert_eq!(context.sample_setting_contact(people[0], home), None);
    }

    #[test]
    fn removing_members_lowers_the_current_but_not_the_bound() {
        let (mut context, people) = context_with(3);
        let home = home_for_all(&mut context, &people);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);

        context.set_setting_member_active(home, people[1], false);
        assert_eq!(context.setting_group(people[1], HOME), None);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        assert_eq!(
            context.sample_setting_contact(people[0], home),
            Some(people[2])
        );

        // Adding them to the group again does not undo the deactivation.
        context.add_setting_member(home, people[1]);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );

        context.set_setting_member_active(home, people[1], true);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            2.0
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
    }

    #[test]
    fn a_kind_added_after_members_exist_widens_their_records() {
        // Memberships in all three kinds before the records are widened.
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let home = home_for_all(&mut context, &people[..3]);
        let work = context.create_setting_group(WORK, ());
        for &person in &people[1..] {
            context.add_setting_member(work, person);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_setting_member_active(work, people[2], false);

        let school = context.add_setting_kind::<Setting>("School", 0.0);
        let class = context.create_setting_group(school, ());
        context.add_setting_member(class, people[0]);
        context.add_setting_member(class, people[3]);
        context.set_itinerary_assignment(Itinerary::new([
            (HOME, 0.25),
            (WORK, 0.25),
            (COMMUNITY, 0.25),
            (school, 0.25),
        ]));

        for &person in &people[..3] {
            assert_eq!(context.setting_group(person, HOME), Some(home));
        }
        assert!(context.setting_member_multiplier(people[0], home) > 0.0);
        assert_eq!(context.setting_group(people[3], HOME), None);
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(context.setting_group(people[1], WORK), Some(work));
        assert_eq!(context.setting_group(people[2], WORK), None);
        assert_eq!(context.setting_group_size(community), 4);
        assert_eq!(context.setting_group(people[1], school), None);
        assert_eq!(context.setting_group_size(class), 2);
        assert_eq!(
            context.sample_setting_contact(people[3], class),
            Some(people[0])
        );

        // Positions still line up: swap-remove, then restore, after widening.
        context.set_setting_member_active(work, people[1], false);
        assert_eq!(context.setting_group_members(work), vec![people[3]]);
        context.set_setting_member_active(work, people[2], true);
        context.set_setting_member_active(work, people[1], true);
        assert_eq!(
            context.setting_group_members(work),
            vec![people[3], people[2], people[1]]
        );
        // p1, p2 have home+work+community (1/3 each), p3 has work+community+school (1/3 each).
        assert!((context.setting_member_multiplier(people[1], work) - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn someone_alone_in_a_group_has_no_multiplier_whatever_alpha() {
        let (mut context, people) = context_with(1);
        let alone = context.create_setting_group(COMMUNITY, ());
        context.add_setting_member(alone, people[0]);
        let home = home_for_all(&mut context, &people);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (COMMUNITY, 0.5)]));
        assert_eq!(context.setting_member_multiplier(people[0], alone), 0.0);
        assert_eq!(context.setting_member_multiplier(people[0], home), 0.0);
    }

    #[test]
    fn reassigning_member_during_excluding_itinerary_updates_max_size() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work_a = context.create_setting_group(WORK, ());
        let work_b = context.create_setting_group(WORK, ());
        context.add_setting_member(work_a, people[0]);
        context.add_setting_member(work_b, people[1]);
        context.add_setting_member(work_b, people[2]);
        context.set_itinerary_assignment(Itinerary::new([(WORK, 1.0)]));
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 1.0);

        // Isolate p0 at home (WORK share is 0).
        let iso = context.set_itinerary_modifier(
            people[0],
            HomeIsolation,
            ItineraryModifier::new().replace(Itinerary::new([(HOME, 1.0)])),
        );
        assert_eq!(context.setting_group(people[0], HOME), Some(home));
        assert_eq!(context.setting_member_share(people[0], work_a), 0.0);

        // Reassign p0 from work_a to work_b while isolating: work_b's max_size accounts for p0.
        context.remove_setting_member(work_a, people[0]);
        context.add_setting_member(work_b, people[0]);
        assert_eq!(context.setting_group_participants(work_b), 2);
        assert_eq!(context.setting_member_multiplier(people[1], work_b), 1.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);

        // Clearing isolation restores p0's participation in work_b within the existing max_size.
        context.clear_itinerary_modifier::<Setting>(iso);
        assert_eq!(context.setting_group_participants(work_b), 3);
        assert_eq!(context.setting_member_multiplier(people[1], work_b), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    fn reactivating_member_after_new_member_joined_stays_within_max_size() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let work = context.create_setting_group(WORK, ());
        context.add_setting_member(work, people[0]);
        context.add_setting_member(work, people[1]);
        context.set_itinerary_assignment(Itinerary::new([(WORK, 1.0)]));
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 1.0);

        context.set_setting_member_active(work, people[0], false);
        // Adding p2 increases assigned count to 3, so max_size updates now.
        context.add_setting_member(work, people[2]);
        assert_eq!(context.setting_member_multiplier(people[1], work), 1.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);

        // Reactivating p0 brings active size to 3, already covered by max_size.
        context.set_setting_member_active(work, people[0], true);
        assert_eq!(context.setting_member_multiplier(people[1], work), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn weighted_many_to_many_splits_kind_share_across_groups() {
        // Teacher: Home 0.5, Work 0.5, split 3:2 across work_b and work_c
        // (effective shares: 0.5 Home, 0.3 work_b, 0.2 work_c).
        let (mut context, people) = context_with_work_alpha(8, 1.0);
        let teacher = people[0];
        let home = home_for_all(&mut context, &people[..2]); // 1 other -> mult 1.0
        let work_b = context.create_setting_group(WORK, ());
        let work_c = context.create_setting_group(WORK, ());

        context.add_setting_member_weighted(work_b, teacher, 3.0);
        context.add_setting_member_weighted(work_c, teacher, 2.0);
        for &p in &people[1..4] {
            context.add_setting_member(work_b, p); // 3 others -> mult 3.0
        }
        for &p in &people[4..8] {
            context.add_setting_member(work_c, p); // 4 others -> mult 4.0
        }

        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        assert_eq!(
            context.setting_groups_of(teacher, WORK),
            vec![work_b, work_c]
        );
        // Effective shares: teacher (0.5 home, 0.3 work_b, 0.2 work_c), p1 (0.5 home, 0.5 work_b),
        // p2..p4 (1.0 work_b each), p4..p8 (1.0 work_c each).
        // Home P = 1.0 -> M = 0.5 (rate 0.25); work_b P = 2.8 -> M = 2.5 (rate 0.75);
        // work_c P = 4.2 -> M = 4.0 (rate 0.80). Total = 1.80.
        assert!((context.current_setting_multiplier::<Setting>(teacher) - 1.8).abs() < 1e-12);
        assert_eq!(context.max_setting_multiplier::<Setting>(teacher), 4.0);

        let draws = 20_000;
        let (mut home_hits, mut b_hits, mut c_hits) = (0usize, 0usize, 0usize);
        for _ in 0..draws {
            match context.sample_setting::<Setting>(teacher).unwrap() {
                (_, g) if g == home => home_hits += 1,
                (_, g) if g == work_b => b_hits += 1,
                (_, g) if g == work_c => c_hits += 1,
                other => panic!("unexpected group {other:?}"),
            }
        }
        assert!((home_hits as f64 / draws as f64 - 0.5).abs() < 0.02);
        assert!((b_hits as f64 / draws as f64 - 0.3).abs() < 0.02);
        assert!((c_hits as f64 / draws as f64 - 0.2).abs() < 0.02);

        // Rate-weighted draws: home 0.25, b 0.75, c 0.80 (sum 1.80).
        let (mut r_home, mut r_b, mut r_c) = (0usize, 0usize, 0usize);
        for _ in 0..draws {
            match sample_setting_by_rate::<Setting, _>(&context, teacher).unwrap() {
                (_, g) if g == home => r_home += 1,
                (_, g) if g == work_b => r_b += 1,
                (_, g) if g == work_c => r_c += 1,
                other => panic!("unexpected group {other:?}"),
            }
        }
        assert!((r_home as f64 / draws as f64 - 0.25 / 1.8).abs() < 0.02);
        assert!((r_b as f64 / draws as f64 - 0.75 / 1.8).abs() < 0.02);
        assert!((r_c as f64 / draws as f64 - 0.80 / 1.8).abs() < 0.02);

        // Itinerary modifier zeroes participation in both workplaces and restores both when cleared.
        let iso = context.set_itinerary_modifier(
            teacher,
            HomeIsolation,
            ItineraryModifier::new().restrict([HOME]),
        );
        assert_eq!(context.setting_group_participants(work_b), 3);
        assert_eq!(context.setting_group_participants(work_c), 4);
        assert_eq!(context.setting_member_share(teacher, work_b), 0.0);
        assert_eq!(context.setting_member_share(teacher, work_c), 0.0);
        context.clear_itinerary_modifier::<Setting>(iso);
        assert_eq!(context.setting_group_participants(work_b), 4);
        assert_eq!(context.setting_group_participants(work_c), 5);

        // Removing the primary group promotes the extra group into the primary slot.
        // Now teacher has 0.5 home (rate 0.25) and 0.5 work_c (P = 4.5, M = 4.0, rate 2.0).
        assert!(context.remove_setting_member(work_b, teacher));
        assert_eq!(context.setting_groups_of(teacher, WORK), vec![work_c]);
        assert_eq!(context.setting_group(teacher, WORK), Some(work_c));
        assert!((context.current_setting_multiplier::<Setting>(teacher) - 2.25).abs() < 1e-12);
    }

    #[test]
    fn closing_and_reopening_setting_group_is_o1_and_preserves_members_and_bound() {
        let (mut context, people) = context_with_work_alpha(6, 1.0);
        let teacher = people[0];
        let home = home_for_all(&mut context, &people[..2]);
        let work_b = context.create_setting_group(WORK, ());
        let work_c = context.create_setting_group(WORK, ());
        context.add_setting_member_weighted(work_b, teacher, 3.0);
        context.add_setting_member_weighted(work_c, teacher, 2.0);
        for &p in &people[1..4] {
            context.add_setting_member(work_b, p);
        }
        for &p in &people[4..6] {
            context.add_setting_member(work_c, p);
        }
        // Individually deactivate people[3] in work_b before closing.
        context.set_setting_member_active(work_b, people[3], false);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        assert!(context.is_setting_group_active(work_b));
        assert_eq!(context.setting_group_size(work_b), 3);
        assert_eq!(context.max_setting_multiplier::<Setting>(teacher), 3.0);

        // Close work_b: size and multiplier drop to 0, teacher's WORK share goes to work_c.
        context.set_setting_group_active(work_b, false);
        assert!(!context.is_setting_group_active(work_b));
        assert_eq!(context.setting_group_size(work_b), 0);
        assert!(context.setting_group_members(work_b).is_empty());
        assert_eq!(context.setting_member_multiplier(teacher, work_b), 0.0);
        assert_eq!(context.setting_groups_of(teacher, WORK), vec![work_c]);
        // Bound retains work_b's max_size so reopening needs no reforecast.
        assert_eq!(context.max_setting_multiplier::<Setting>(teacher), 3.0);
        // p1 now spends 1.0 at home (P_home = 1.5, M = 1.0 -> 0.5); work_c P = 2.5 (M = 2.0 -> 1.0).
        assert!((context.current_setting_multiplier::<Setting>(teacher) - 1.5).abs() < 1e-12);

        // Close work_c too: teacher spends 100% at home.
        context.set_setting_group_active(work_c, false);
        assert!(context.setting_groups_of(teacher, WORK).is_empty());
        for _ in 0..20 {
            assert_eq!(
                context.sample_setting::<Setting>(teacher),
                Some((HOME, home))
            );
        }

        // Reopen work_b: active members return, people[3] remains individually inactive.
        context.set_setting_group_active(work_b, true);
        assert!(context.is_setting_group_active(work_b));
        assert_eq!(context.setting_group_size(work_b), 3);
        assert_eq!(context.setting_groups_of(teacher, WORK), vec![work_b]);
        assert!(!context.setting_group_members(work_b).contains(&people[3]));
    }

    #[test]
    fn closing_and_reopening_large_group_updates_other_groups_in_place() {
        let (mut context, people) = context_with_work_alpha(25, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK, ());
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_itinerary_assignment(Itinerary::new([
            (HOME, 0.25),
            (WORK, 0.5),
            (COMMUNITY, 0.25),
        ]));

        // Prime all caches.
        let home_open = group_effective_size(&context, home);
        let comm_open = group_effective_size(&context, community);
        assert!((home_open - 0.5).abs() < 1e-12);
        // p0, p1 have 0.25 community; p2..p25 (23 people) have 0.25 / 0.75 = 1/3 community.
        let expected_comm_open = 2.0 * 0.25 + 23.0 / 3.0;
        assert!((comm_open - expected_comm_open).abs() < 1e-12);

        // Close large work group: p0, p1 jump to 0.5 home / 0.5 community; p2..p25 jump to 1.0 comm.
        context.set_setting_group_active(work, false);
        assert_eq!(group_effective_size(&context, work), 0.0);
        assert!((group_effective_size(&context, home) - 1.0).abs() < 1e-12);
        assert!((group_effective_size(&context, community) - 24.0).abs() < 1e-12);

        // Reopen work group: all effective sizes return to their exact open values.
        context.set_setting_group_active(work, true);
        assert!((group_effective_size(&context, home) - home_open).abs() < 1e-12);
        assert!((group_effective_size(&context, community) - comm_open).abs() < 1e-12);
        assert!(
            (group_effective_size(&context, work) - (2.0 * 0.5 + 23.0 * (2.0 / 3.0))).abs() < 1e-12
        );
    }

    #[test]
    fn randomized_operations_match_brute_force_oracle_and_preserve_all_invariants() {
        use crate::rand::rngs::SmallRng;
        use crate::rand::{RngExt, SeedableRng};

        let mut rng = SmallRng::seed_from_u64(0xC0DE_5EED);
        let (mut context, mut people) = context_with_work_alpha(24, 0.5);
        // Add a 4th setting kind with alpha > 1.0 to stress max_bound_for_size too.
        let gym = context.add_setting_kind::<Setting>("Gym", 1.5);

        let home_a = context.create_setting_group(HOME, ());
        let home_b = context.create_setting_group(HOME, ());
        let work_large = context.create_setting_group(WORK, ());
        let work_small = context.create_setting_group(WORK, ());
        let community = context.create_population_setting_group(COMMUNITY, ());
        let comm_bubble = context.create_setting_group(COMMUNITY, ());
        let gym_large = context.create_setting_group(gym, ());

        let all_groups: Vec<(Setting, SettingGroupId<Setting>, bool)> = vec![
            (HOME, home_a, false),
            (HOME, home_b, false),
            (WORK, work_large, false),
            (WORK, work_small, false),
            (COMMUNITY, community, true),
            (COMMUNITY, comm_bubble, false),
            (gym, gym_large, false),
        ];
        let list_groups: Vec<SettingGroupId<Setting>> = all_groups
            .iter()
            .filter(|&&(_, _, is_pop)| !is_pop)
            .map(|&(_, g, _)| g)
            .collect();

        // Populate initial groups so work_large and gym_large start > 16 members.
        for (i, &p) in people.iter().enumerate() {
            context.add_setting_member(if i % 2 == 0 { home_a } else { home_b }, p);
            if i < 20 {
                context.add_setting_member(work_large, p);
            }
            if i < 5 {
                context.add_setting_member_weighted(work_small, p, 2.0);
            }
            if i >= 20 {
                context.add_setting_member(comm_bubble, p);
            }
            if i < 19 {
                context.add_setting_member(gym_large, p);
            }
        }

        let kinds = [HOME, WORK, COMMUNITY, gym];
        let random_itinerary = |rng: &mut SmallRng| -> Itinerary<Setting> {
            loop {
                let mut entries = Vec::new();
                for &k in &kinds {
                    if rng.random_bool(0.65) {
                        let w: f64 = rng.random_range(1..=5) as f64;
                        entries.push((k, w));
                    }
                }
                if !entries.is_empty() {
                    let mut it = Itinerary::new(entries);
                    if rng.random_bool(0.25) {
                        let from = kinds[rng.random_range(0..kinds.len())];
                        let to = kinds[rng.random_range(0..kinds.len())];
                        let frac = rng.random_range(1..=4) as f64 * 0.25;
                        it = it.redirect(from, [(to, frac)]);
                    }
                    return it;
                }
            }
        };

        let adult_it = Itinerary::new([(HOME, 0.2), (WORK, 0.4), (COMMUNITY, 0.2), (gym, 0.2)]);
        let child_it = Itinerary::new([(HOME, 0.5), (WORK, 0.1), (COMMUNITY, 0.3), (gym, 0.1)]);
        context.set_itinerary_assignment(ItineraryAssignment::by_property(move |age: AgeGroup| {
            match age {
                AgeGroup::Adult => adult_it,
                AgeGroup::Child => child_it,
            }
        }));

        for step in 0..400 {
            let op = rng.random_range(0..100);
            let person = people[rng.random_range(0..people.len())];
            match op {
                0..=17 => {
                    // Add/update weighted member (including moving back to population group).
                    let (_, group, _) = all_groups[rng.random_range(0..all_groups.len())];
                    let weight = rng.random_range(1..=5) as f64;
                    context.add_setting_member_weighted(group, person, weight);
                }
                18..=27 => {
                    let group = list_groups[rng.random_range(0..list_groups.len())];
                    context.remove_setting_member(group, person);
                }
                28..=39 => {
                    let group = list_groups[rng.random_range(0..list_groups.len())];
                    let active = rng.random_bool(0.5);
                    context.set_setting_member_active(group, person, active);
                }
                40..=49 => {
                    let (_, group, _) = all_groups[rng.random_range(0..all_groups.len())];
                    let active = rng.random_bool(0.6);
                    context.set_setting_group_active(group, active);
                }
                50..=59 => {
                    let it = random_itinerary(&mut rng);
                    match rng.random_range(0..4) {
                        0 => {
                            context.set_itinerary_modifier(
                                person,
                                CustomItinerary,
                                ItineraryModifier::new().replace(it),
                            );
                        }
                        1 => {
                            let kept = kinds[rng.random_range(0..kinds.len())];
                            context.set_itinerary_modifier(
                                person,
                                HomeIsolation,
                                ItineraryModifier::new().restrict([kept]).priority(10),
                            );
                        }
                        2 => {
                            let from = kinds[rng.random_range(0..kinds.len())];
                            let to = kinds[rng.random_range(0..kinds.len())];
                            context.set_itinerary_modifier(
                                person,
                                Quarantine,
                                ItineraryModifier::new()
                                    .redirect(from, [(to, 0.5)])
                                    .priority(5),
                            );
                        }
                        _ => {
                            context.set_itinerary_modifier(
                                person,
                                Hospitalized,
                                ItineraryModifier::<Setting>::new().clear().priority(20),
                            );
                        }
                    }
                }
                60..=66 => match rng.random_range(0..4) {
                    0 => context.remove_itinerary_modifier::<Setting>(person, CustomItinerary),
                    1 => context.remove_itinerary_modifier::<Setting>(person, HomeIsolation),
                    2 => context.remove_itinerary_modifier::<Setting>(person, Quarantine),
                    _ => context.remove_itinerary_modifier::<Setting>(person, Hospitalized),
                },
                67..=74 => match rng.random_range(0..4) {
                    0 => {
                        context.set_itinerary_policy(
                            Weekend,
                            ItineraryModifier::new()
                                .redirect(WORK, [(HOME, 0.5), (COMMUNITY, 0.5)]),
                        );
                    }
                    1 => {
                        context.clear_itinerary_policy::<Setting>(Weekend);
                    }
                    2 => {
                        context.set_itinerary_policy(
                            ChildStayHome,
                            ItineraryModifier::new()
                                .exclude([WORK])
                                .when_property(|is_child: IsChild| is_child.0)
                                .priority(2),
                        );
                    }
                    _ => {
                        context.clear_itinerary_policy::<Setting>(ChildStayHome);
                    }
                },
                75..=89 => {
                    let next_age = if rng.random_bool(0.5) {
                        AgeGroup::Child
                    } else {
                        AgeGroup::Adult
                    };
                    context.set_property(person, next_age);
                }
                90..=94 => {
                    // Switch itinerary assignment mode (global / direct prop / derived prop / closure).
                    match rng.random_range(0..4) {
                        0 => context.set_itinerary_assignment(random_itinerary(&mut rng)),
                        1 => {
                            let a = random_itinerary(&mut rng);
                            let c = random_itinerary(&mut rng);
                            context.set_itinerary_assignment(ItineraryAssignment::by_property(
                                move |age: AgeGroup| match age {
                                    AgeGroup::Adult => a,
                                    AgeGroup::Child => c,
                                },
                            ));
                        }
                        2 => {
                            let a = random_itinerary(&mut rng);
                            let c = random_itinerary(&mut rng);
                            context.set_itinerary_assignment(ItineraryAssignment::by_property(
                                move |is_child: IsChild| if is_child.0 { c } else { a },
                            ));
                        }
                        _ => {
                            let a = random_itinerary(&mut rng);
                            let c = random_itinerary(&mut rng);
                            context.set_itinerary_assignment(move |ctx: &Context, p: PersonId| {
                                if ctx.get_property::<Person, IsChild>(p).0 {
                                    c
                                } else {
                                    a
                                }
                            });
                        }
                    }
                }
                _ => {
                    // Add a brand new entity mid-simulation (automatically joins population group).
                    let newcomer = context.add_entity(Person).unwrap();
                    people.push(newcomer);
                }
            }

            // If currently in individual-closure mode and step mutated AgeGroup, invalidate cache as documented.
            let store_ref = Setting::store(&context);
            let is_individual_without_hook = store_ref.unsubscribe_assignment.is_none()
                && matches!(
                    store_ref.assignment.as_ref().map(|a| &a.assign),
                    Some(Assign::Individual(_))
                );
            if is_individual_without_hook && (75..=89).contains(&op) {
                Setting::store_mut(&mut context).invalidate_all_participation();
            }

            // Verify EVERY group and EVERY person against a brute-force oracle!
            let store = Setting::store(&context);
            for &(setting, group, is_pop) in &all_groups {
                let cached = store.group_participation(&context, setting, group.index);
                let mut oracle_total = 0.0;
                let mut oracle_participants = 0usize;
                let mut oracle_min = f64::INFINITY;
                let mut oracle_max = 0.0_f64;

                for &p in &people {
                    let s = context.setting_member_share(p, group);
                    if s > 0.0 {
                        oracle_total += s;
                        oracle_participants += 1;
                        oracle_min = oracle_min.min(s);
                        oracle_max = oracle_max.max(s);
                    }
                }

                assert!(
                    (cached.total - oracle_total).abs() < 1e-8,
                    "step {step} group {group:?} (is_pop={is_pop}): cached total {} != oracle {}",
                    cached.total,
                    oracle_total
                );
                assert_eq!(
                    cached.participants as usize, oracle_participants,
                    "step {step} group {group:?}: cached participants != oracle"
                );
                if oracle_participants > 0 {
                    assert!(
                        cached.max_share + 1e-12 >= oracle_max,
                        "step {step} group {group:?}: cached max_share {} < oracle max {}",
                        cached.max_share,
                        oracle_max
                    );
                }
                if cached.uniform && oracle_participants >= 2 {
                    assert!(
                        (oracle_max - oracle_min) <= 1e-10,
                        "step {step} group {group:?}: marked uniform but shares span [{oracle_min}, {oracle_max}]"
                    );
                }

                let alpha = store.alpha(setting);
                let oracle_scale = scale_for_effective_size(alpha, oracle_total);
                for &p in &people {
                    let share = context.setting_member_share(p, group);
                    let got_mult = context.setting_member_multiplier(p, group);
                    let expected_mult = if oracle_participants <= 1 || share <= 0.0 {
                        0.0
                    } else {
                        let others = (oracle_total - share).max(0.0);
                        if others <= 1e-12 {
                            0.0
                        } else {
                            others * oracle_scale
                        }
                    };
                    assert!(
                        (got_mult - expected_mult).abs() < 1e-8,
                        "step {step} person {p:?} group {group:?}: mult {got_mult} != oracle {expected_mult}"
                    );
                    let bound = context.max_setting_multiplier::<Setting>(p);
                    assert!(
                        got_mult <= bound + 1e-8,
                        "step {step} person {p:?} group {group:?}: mult {got_mult} exceeded bound {bound}"
                    );
                }
            }

            // Verify current_setting_multiplier and sampler validity on sampled people.
            for _ in 0..5 {
                let p = people[rng.random_range(0..people.len())];
                let mut oracle_current = 0.0;
                for &(_, group, _) in &all_groups {
                    let share = context.setting_member_share(p, group);
                    if share > 0.0 {
                        oracle_current += share * context.setting_member_multiplier(p, group);
                    }
                }
                let got_current = context.current_setting_multiplier::<Setting>(p);
                assert!(
                    (got_current - oracle_current).abs() < 1e-8,
                    "step {step} person {p:?}: current {got_current} != oracle {oracle_current}"
                );
                assert!(got_current <= context.max_setting_multiplier::<Setting>(p) + 1e-8);

                let (_, group, _) = all_groups[rng.random_range(0..all_groups.len())];
                let my_share = context.setting_member_share(p, group);
                let other_total = group_effective_size(&context, group) - my_share;
                let contact = context.sample_setting_contact(p, group);
                if other_total > 1e-9 {
                    let c = contact.unwrap_or_else(|| {
                        panic!("step {step} p={p:?} group={group:?}: expected contact with other_total={other_total}")
                    });
                    assert_ne!(c, p);
                    assert!(
                        context.setting_member_share(c, group) > 0.0,
                        "step {step} p={p:?} group={group:?}: sampled zero-share contact {c:?}"
                    );
                } else if other_total <= 1e-12 {
                    assert_eq!(contact, None);
                }
            }
        }
    }
}
