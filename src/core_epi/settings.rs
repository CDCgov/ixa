//! Settings: named kinds of place (household, school, ...) whose instances
//! group people, with a density exponent per kind and an itinerary per person
//! saying how their time is split across kinds.
//!
//! The multiplier on intrinsic infectiousness in a group of `n` people is
//! `(n - 1)^alpha`. Define the kind type with
//! [`define_settings!`](crate::define_settings); the rest is [`SettingsExt`].
//! The `core_epi` topic in the book covers the two ways a
//! [`TransmissionManager`](super::TransmissionManager) can use them.

use std::cell::Cell;
use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;

use smallvec::SmallVec;

use crate::core_epi::itinerary_modifiers::{ItineraryModifier, ItineraryModifiers};
use crate::core_epi::modifier_kinds::{ModifierKey, ModifierKind};
use crate::core_epi::regions::{region_depth, RegionId, RegionsExt};
use crate::data_structures::entity_map::EntityMap;
use crate::entity::property::Property;
use crate::entity::property_list::PropertyList;
use crate::entity::{Entity, EntityId, PopulationIterator};
use crate::hashing::one_shot_128;
use crate::rand::{Rng, RngExt};
use crate::random::sample_single_excluding;
use crate::{
    define_rng, Context, ContextBase, ContextEntitiesExt, ContextRandomExt, EntityPropertyTuple,
    HashMap,
};

define_rng!(CoreEpiSettingsRng);

/// The most kinds one setting type may have.
pub const MAX_SETTINGS: usize = 8;
const _: () = assert!(MAX_SETTINGS <= u8::BITS as usize);

/// A kind of setting (household, school, ...): a value of the type made by
/// [`define_settings!`](crate::define_settings), either declared there or
/// added at run time with [`add_setting_kind`](SettingsExt::add_setting_kind).
pub trait SettingKind: Copy + Eq + Debug + 'static {
    /// The entity whose members the groups hold, e.g. the model's `Person`.
    type Entity: Entity;

    /// Position among the kinds, in the order they were added.
    fn index(self) -> usize;

    #[doc(hidden)]
    fn from_index(index: usize) -> Self;

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &SettingsStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut SettingsStore<Self>;
}

/// The region of the group of `setting` that `person` belongs to (active or
/// inactive), if it has one.
pub(super) fn region_of_setting<S: SettingKind>(
    context: &Context,
    person: EntityId<S::Entity>,
    setting: S,
) -> Option<RegionId> {
    let store = S::store(context);
    let group = store.remembered_group_of(person, setting)?;
    store.groups[group as usize].region
}

/// Defines the type of an entity's setting kinds and the storage behind it.
/// Kinds listed in braces are constants of the type (`Setting::Household`),
/// named after the identifier or the string given, and need
/// [`set_setting_alpha`](SettingsExt::set_setting_alpha) before their first
/// group. More kinds can be added at run time with
/// [`add_setting_kind`](SettingsExt::add_setting_kind), so they can come from
/// a parameters file.
///
/// ```
/// use ixa::core_epi::SettingsExt;
/// use ixa::prelude::*;
/// define_entity!(Person);
/// ixa::define_settings!(pub Setting for Person { Household, School = "school" });
///
/// let mut context = Context::new();
/// context.set_setting_alpha(Setting::Household, 1.0);
/// let home = context.create_setting_group(Setting::Household);
/// assert_eq!(context.setting_name(Setting::School), "school");
/// let church = context.add_setting_kind::<Setting>("church", 0.5);
/// assert_eq!(context.setting_kinds::<Setting>(), [Setting::Household, Setting::School, church]);
/// ```
///
/// Without braces every kind is added at run time:
///
/// ```
/// use ixa::prelude::*;
/// define_entity!(Person);
/// ixa::define_settings!(pub Setting for Person);
/// ```
#[macro_export]
macro_rules! define_settings {
    ($vis:vis $name:ident for $entity:ty) => {
        $crate::define_settings!(@define $vis $name for $entity, []);
    };
    ($vis:vis $name:ident for $entity:ty {
        $($kind:ident $(= $kind_name:literal)?),+ $(,)?
    }) => {
        $crate::define_settings!(
            @define $vis $name for $entity,
            [$($crate::__setting_kind_name!($kind $(= $kind_name)?)),+]
        );

        $crate::paste::paste! {
            // Numbers the declared kinds in order.
            #[doc(hidden)]
            #[allow(dead_code, clippy::enum_variant_names)]
            #[repr(u8)]
            enum [<$name KindIndex>] {
                $($kind),+
            }

            #[allow(non_upper_case_globals)]
            impl $name {
                $(
                    #[doc = concat!("The `", stringify!($kind), "` kind.")]
                    pub const $kind: $name = $name([<$name KindIndex>]::$kind as u8);
                )+
            }
        }

        const _: () = assert!(
            [$(stringify!($kind)),+].len() <= $crate::core_epi::settings::MAX_SETTINGS,
            "too many setting kinds declared"
        );
    };
    (@define $vis:vis $name:ident for $entity:ty, [$($kind_name:expr),*]) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis struct $name(u8);

        $crate::paste::paste! {
            $crate::define_data_plugin!(
                [<$name SettingsPlugin>],
                $crate::core_epi::settings::SettingsStore<$name>,
                $crate::core_epi::settings::SettingsStore::with_kinds(&[$($kind_name),*])
            );

            impl $crate::core_epi::settings::SettingKind for $name {
                type Entity = $entity;

                fn index(self) -> usize {
                    self.0 as usize
                }

                fn from_index(index: usize) -> Self {
                    Self(u8::try_from(index).expect("too many setting kinds"))
                }

                fn store<C: $crate::ContextBase>(
                    context: &C,
                ) -> &$crate::core_epi::settings::SettingsStore<Self> {
                    context.get_data([<$name SettingsPlugin>])
                }

                fn store_mut<C: $crate::ContextBase>(
                    context: &mut C,
                ) -> &mut $crate::core_epi::settings::SettingsStore<Self> {
                    context.get_data_mut([<$name SettingsPlugin>])
                }
            }
        }
    };
}

/// The name of a kind declared in [`define_settings!`](crate::define_settings).
#[doc(hidden)]
#[macro_export]
macro_rules! __setting_kind_name {
    ($kind:ident) => {
        stringify!($kind)
    };
    ($kind:ident = $kind_name:literal) => {
        $kind_name
    };
}

/// One instance of a setting kind: a particular household, school, ...
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SettingGroupId<S> {
    index: u32,
    kind: PhantomData<S>,
}

impl<S> SettingGroupId<S> {
    fn new(index: u32) -> Self {
        Self {
            index,
            kind: PhantomData,
        }
    }
}

/// Zero-allocation iterator over the members of a setting group, returned by
/// [`SettingsExt::setting_group_members_iter`] and
/// [`SettingsExt::setting_group_active_members_iter`].
pub struct SettingGroupMembers<'a, S: SettingKind> {
    inner: SettingGroupMembersInner<'a, S>,
}

enum SettingGroupMembersInner<'a, S: SettingKind> {
    List(std::slice::Iter<'a, u32>),
    Population {
        store: &'a SettingsStore<S>,
        setting: S,
        iter: PopulationIterator<S::Entity>,
    },
}

impl<S: SettingKind> Iterator for SettingGroupMembers<'_, S> {
    type Item = EntityId<S::Entity>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            SettingGroupMembersInner::List(iter) => {
                iter.next().map(|&index| EntityId::new(index as usize))
            }
            SettingGroupMembersInner::Population {
                store,
                setting,
                iter,
            } => iter.find(|&person| store.member(person, *setting).group == NO_GROUP),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.inner {
            SettingGroupMembersInner::List(iter) => iter.size_hint(),
            SettingGroupMembersInner::Population { iter, .. } => (0, iter.size_hint().1),
        }
    }
}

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

    pub(super) fn ratios(&self) -> &[f64; MAX_SETTINGS] {
        &self.ratios
    }

    pub(super) fn from_ratios(ratios: [f64; MAX_SETTINGS]) -> Self {
        Self {
            ratios,
            kind: PhantomData,
        }
    }
}

type IndividualFn<S> = Box<dyn Fn(&Context, EntityId<<S as SettingKind>::Entity>) -> Itinerary<S>>;

/// Where people's itineraries come from: one for everyone, one per value of a
/// property, or one computed per person. Resolved on every lookup.
pub struct ItineraryAssignment<S: SettingKind>(Assign<S>);

enum Assign<S: SettingKind> {
    Global(Itinerary<S>),
    Individual(IndividualFn<S>),
}

impl<S: SettingKind> ItineraryAssignment<S> {
    /// The same itinerary for everyone.
    pub fn global(itinerary: Itinerary<S>) -> Self {
        Self(Assign::Global(itinerary))
    }

    /// An itinerary per value of property `P`, from the person's current value.
    pub fn by_property<P, F>(f: F) -> Self
    where
        P: Property<S::Entity>,
        F: Fn(P) -> Itinerary<S> + 'static,
    {
        Self::individual(move |context, person| f(context.get_property(person)))
    }

    /// An itinerary per person.
    pub fn individual<F>(f: F) -> Self
    where
        F: Fn(&Context, EntityId<S::Entity>) -> Itinerary<S> + 'static,
    {
        Self(Assign::Individual(Box::new(f)))
    }

    fn resolve(&self, context: &Context, person: EntityId<S::Entity>) -> Itinerary<S> {
        match &self.0 {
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

/// `(n - 1)^alpha` for a group of `n`; 0 for an empty group or a person
/// alone, whatever `alpha`. The common exponents skip the `powf`.
fn density_multiplier(alpha: f64, n: usize) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    let others = (n - 1) as f64;
    if alpha == 0.0 {
        1.0
    } else if alpha == 1.0 {
        others
    } else {
        others.powf(alpha)
    }
}

fn assert_valid_alpha(name: &str, alpha: f64) {
    assert!(
        alpha.is_finite() && alpha >= 0.0,
        "alpha for setting {name} must be finite and non-negative, got {alpha}"
    );
}

/// Position of a member who has left their group but remembers it.
/// Position of a person not in any list group of that kind.
const NO_POSITION: u32 = u32::MAX;
/// Group of a person who never had one of that kind.
const NO_GROUP: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Member {
    group: u32,
    position: u32,
}

impl Member {
    const NONE: Self = Self {
        group: NO_GROUP,
        position: NO_POSITION,
    };
}

/// A group's `(n - 1)^alpha` at its current and at its largest ever size.
#[derive(Clone, Copy)]
struct Multipliers {
    current: f64,
    largest: f64,
}

struct Kind {
    name: String,
    /// `None` for a declared kind until its alpha is set, which has to
    /// happen before its first group.
    alpha: Option<f64>,
    /// A group everyone is in without an entry in `memberships`.
    population_group: Option<u32>,
    /// People with a list group of this kind, current or remembered, who are
    /// therefore not in the population group.
    in_list_groups: usize,
    /// Groups created by external key, e.g. a line list's household ids.
    keys: HashMap<u128, u32>,
}

struct Group {
    kind: usize,
    /// Assigned member indices, partitioned with active members in
    /// `members[..active]` and inactive members in `members[active..]`.
    members: SmallVec<[u32; 4]>,
    /// Number of currently active members (`0 <= active <= members.len()`).
    active: usize,
    /// Largest assigned member count (`members.len()`) the group has ever had.
    max_size: usize,
    /// Computed on the first read after a membership change, so that bulk
    /// loading pays no `powf` per member.
    cached_multipliers: Cell<Option<Multipliers>>,
    /// Where the group is located, if the model said.
    region: Option<RegionId>,
}

impl Group {
    fn invalidate_cache(&mut self) {
        self.cached_multipliers.set(None);
    }

    fn active_members(&self) -> &[u32] {
        &self.members[..self.active]
    }

    fn multipliers(&self, alpha: f64) -> Multipliers {
        if let Some(cached) = self.cached_multipliers.get() {
            return cached;
        }
        let multipliers = Multipliers {
            current: density_multiplier(alpha, self.active),
            largest: density_multiplier(alpha, self.max_size),
        };
        self.cached_multipliers.set(Some(multipliers));
        multipliers
    }
}

/// Storage for one setting type; defined per type by
/// [`define_settings!`](crate::define_settings).
pub struct SettingsStore<S: SettingKind> {
    kinds: Vec<Kind>,
    /// One `Member` per person per kind, person-major with stride
    /// `kinds.len()`, so an attempt's lookups across kinds share a cache line.
    memberships: Vec<Member>,
    groups: Vec<Group>,
    assignment: Option<ItineraryAssignment<S>>,
    /// Per-person overrides of the assignment.
    itineraries: EntityMap<S::Entity, Itinerary<S>>,
    /// Bit per kind index: kinds the person was explicitly deactivated in via
    /// [`SettingsExt::deactivate_setting_member`].
    inactive: EntityMap<S::Entity, u8>,
    /// Keyed deactivations per person: `(modifier_key, kind_bitmask)` set via
    /// [`SettingsExt::deactivate_setting_member_for`].
    inactive_by: EntityMap<S::Entity, SmallVec<[(ModifierKey, u8); 2]>>,
    /// Setting groups indexed by `(setting_index, region)`, including every
    /// ancestor region of each group's assigned region.
    groups_by_region: HashMap<(usize, RegionId), Vec<SettingGroupId<S>>>,
    /// Group- and region-scoped modifiers applied on top of each person's
    /// itinerary.
    itinerary_modifiers: ItineraryModifiers<S>,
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
            groups: Vec::new(),
            assignment: None,
            itineraries: EntityMap::new(),
            inactive: EntityMap::new(),
            inactive_by: EntityMap::new(),
            groups_by_region: HashMap::default(),
            itinerary_modifiers: ItineraryModifiers::default(),
        }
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
    fn add_kind(&mut self, name: String, alpha: Option<f64>) -> S {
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
            keys: HashMap::default(),
        });
        S::from_index(old_stride)
    }

    /// The alpha of a kind that has groups.
    fn alpha(&self, setting: S) -> f64 {
        self.kinds[setting.index()]
            .alpha
            .expect("a setting kind with groups has an alpha")
    }

    fn is_population_group(&self, setting: S, group: u32) -> bool {
        self.kinds[setting.index()].population_group == Some(group)
    }

    /// Size of the population group of `setting` among `population` people:
    /// everyone without a list group of that kind.
    fn population_group_size(&self, setting: S, population: usize) -> usize {
        population - self.kinds[setting.index()].in_list_groups
    }

    /// `person`'s membership record of `setting`; `Member::NONE` if they never
    /// had a group of it.
    fn member(&self, person: EntityId<S::Entity>, setting: S) -> Member {
        debug_assert!(setting.index() < self.kinds.len(), "unknown setting kind");
        self.memberships
            .get(person.0 * self.kinds.len() + setting.index())
            .copied()
            .unwrap_or(Member::NONE)
    }

    fn member_mut(&mut self, person: EntityId<S::Entity>, setting: S) -> &mut Member {
        let stride = self.kinds.len();
        debug_assert!(setting.index() < stride, "unknown setting kind");
        let index = person.0 * stride + setting.index();
        if index >= self.memberships.len() {
            self.memberships
                .resize((person.0 + 1) * stride, Member::NONE);
        }
        &mut self.memberships[index]
    }

    /// The group `person` is in now, if any.
    fn group_of(&self, person: EntityId<S::Entity>, setting: S) -> Option<u32> {
        let member = self.member(person, setting);
        if member.group == NO_GROUP {
            self.kinds[setting.index()].population_group
        } else {
            ((member.position as usize) < self.groups[member.group as usize].active)
                .then_some(member.group)
        }
    }

    /// The group `person` is in or was removed from, if any.
    fn remembered_group_of(&self, person: EntityId<S::Entity>, setting: S) -> Option<u32> {
        let member = self.member(person, setting);
        if member.group == NO_GROUP {
            self.kinds[setting.index()].population_group
        } else {
            Some(member.group)
        }
    }

    /// The current multiplier of the group `person` is in now, given the
    /// population size for a population group; `None` without a group.
    fn current_multiplier(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
        population: usize,
    ) -> Option<f64> {
        let group = self.group_of(person, setting)?;
        Some(self.group_multipliers(group, setting, population).current)
    }

    fn group_multipliers(&self, group: u32, setting: S, population: usize) -> Multipliers {
        if self.is_population_group(setting, group) {
            // A population group has no largest-ever size.
            let size = self.population_group_size(setting, population);
            let multiplier = density_multiplier(self.alpha(setting), size);
            Multipliers {
                current: multiplier,
                largest: multiplier,
            }
        } else {
            self.groups[group as usize].multipliers(self.alpha(setting))
        }
    }

    fn mask_base(&self, person: EntityId<S::Entity>, base: Itinerary<S>) -> Itinerary<S> {
        // Mask out settings `person` has no group in, so phantom weights from
        // a global itinerary are not exposed or redirected into active
        // settings. If `person` belongs to no groups at all, keep `base`.
        let mut masked = [0.0; MAX_SETTINGS];
        let mut sum = 0.0;
        for (setting, ratio) in base.entries() {
            if self.remembered_group_of(person, setting).is_some() {
                masked[setting.index()] = ratio;
                sum += ratio;
            }
        }
        if sum > 0.0 {
            if (sum - 1.0).abs() > f64::EPSILON {
                for ratio in &mut masked {
                    *ratio /= sum;
                }
            }
            Itinerary::from_ratios(masked)
        } else {
            base
        }
    }

    fn base_itinerary(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
    ) -> Option<Itinerary<S>> {
        self.itineraries
            .get(person)
            .copied()
            .or_else(|| Some(self.assignment.as_ref()?.resolve(context, person)))
    }

    fn itinerary(&self, context: &Context, person: EntityId<S::Entity>) -> Option<Itinerary<S>> {
        let base = self.base_itinerary(context, person)?;
        let masked = self.mask_base(person, base);
        if self.itinerary_modifiers.is_empty() {
            Some(masked)
        } else {
            Some(self.itinerary_modifiers.apply(context, person, masked))
        }
    }

    /// Hot-path itinerary for sampling and multiplier reads that already
    /// filter by `group_of`: skips masking when no itinerary modifiers exist.
    fn itinerary_for_sampling(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
    ) -> Option<Itinerary<S>> {
        let base = self.base_itinerary(context, person)?;
        if self.itinerary_modifiers.is_empty() {
            Some(base)
        } else {
            let masked = self.mask_base(person, base);
            Some(self.itinerary_modifiers.apply(context, person, masked))
        }
    }

    fn is_inactive(&self, person: EntityId<S::Entity>, setting: S) -> bool {
        let bit = 1_u8 << setting.index();
        if self
            .inactive
            .get(person)
            .is_some_and(|&bits| bits & bit != 0)
        {
            return true;
        }
        self.inactive_by
            .get(person)
            .is_some_and(|entries| entries.iter().any(|&(_, bits)| bits & bit != 0))
    }

    fn set_inactive(&mut self, person: EntityId<S::Entity>, setting: S, inactive: bool) {
        let bit = 1_u8 << setting.index();
        if inactive {
            let bits = self.inactive.get_or_insert_with(person, || 0);
            *bits |= bit;
        } else if let Some(bits) = self.inactive.get_mut(person) {
            *bits &= !bit;
            if *bits == 0 {
                let _ = self.inactive.remove(person);
            }
        }
    }

    fn set_inactive_for(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        key: ModifierKey,
        inactive: bool,
    ) {
        let bit = 1_u8 << setting.index();
        if inactive {
            let entries = self.inactive_by.get_or_insert_with(person, SmallVec::new);
            if let Some((_, bits)) = entries.iter_mut().find(|(k, _)| *k == key) {
                *bits |= bit;
            } else {
                entries.push((key, bit));
            }
        } else if let Some(entries) = self.inactive_by.get_mut(person) {
            if let Some(pos) = entries.iter().position(|(k, _)| *k == key) {
                entries[pos].1 &= !bit;
                if entries[pos].1 == 0 {
                    entries.swap_remove(pos);
                }
            }
            if entries.is_empty() {
                let _ = self.inactive_by.remove(person);
            }
        }
    }

    fn clear_all_inactive_for_setting(&mut self, person: EntityId<S::Entity>, setting: S) {
        self.set_inactive(person, setting, false);
        let bit = 1_u8 << setting.index();
        if let Some(entries) = self.inactive_by.get_mut(person) {
            entries.retain_mut(|(_, bits)| {
                *bits &= !bit;
                *bits != 0
            });
            if entries.is_empty() {
                let _ = self.inactive_by.remove(person);
            }
        }
    }

    fn should_be_active(&self, person: EntityId<S::Entity>, setting: S) -> bool {
        let member = self.member(person, setting);
        member.group != NO_GROUP
            && !self.is_inactive(person, setting)
            && self
                .itineraries
                .get(person)
                .is_none_or(|itinerary| itinerary.ratio(setting) > 0.0)
    }

    /// Move `person` from the active prefix into the inactive tail of their
    /// list group, keeping their assigned group remembered.
    fn deactivate(&mut self, person: EntityId<S::Entity>, setting: S) {
        let member = self.member(person, setting);
        if member.group == NO_GROUP {
            return;
        }
        let pos = member.position as usize;
        let group = &mut self.groups[member.group as usize];
        if pos >= group.active {
            return;
        }
        let last_active = group.active - 1;
        group.members.swap(pos, last_active);
        group.active = last_active;
        let swapped = group.members[pos];
        group.invalidate_cache();
        if pos != last_active {
            self.member_mut(EntityId::new(swapped as usize), setting)
                .position = pos as u32;
        }
        self.member_mut(person, setting).position = last_active as u32;
    }

    /// Remove `person` completely from their current list group.
    fn remove_from_group(&mut self, person: EntityId<S::Entity>, setting: S) {
        self.deactivate(person, setting);
        let member = self.member(person, setting);
        if member.group == NO_GROUP {
            return;
        }
        let pos = member.position as usize;
        let group = &mut self.groups[member.group as usize];
        group.members.swap_remove(pos);
        let moved = group.members.get(pos).copied();
        if let Some(moved) = moved {
            self.member_mut(EntityId::new(moved as usize), setting)
                .position = pos as u32;
        }
        *self.member_mut(person, setting) = Member::NONE;
    }

    /// Reconcile whether `person` is in their list group's active prefix
    /// with their assigned group, explicit deactivation, and itinerary override.
    fn sync_active(&mut self, person: EntityId<S::Entity>, setting: S) {
        let member = self.member(person, setting);
        if member.group == NO_GROUP {
            return;
        }
        let pos = member.position as usize;
        let is_active = pos < self.groups[member.group as usize].active;
        let should_be_active = self.should_be_active(person, setting);
        if is_active == should_be_active {
            return;
        }
        if should_be_active {
            let group = &mut self.groups[member.group as usize];
            let first_inactive = group.active;
            group.members.swap(pos, first_inactive);
            group.active += 1;
            let swapped = group.members[pos];
            group.invalidate_cache();
            if pos != first_inactive {
                self.member_mut(EntityId::new(swapped as usize), setting)
                    .position = pos as u32;
            }
            self.member_mut(person, setting).position = first_inactive as u32;
        } else {
            self.deactivate(person, setting);
        }
    }

    fn sample_contact<R: Rng>(
        &self,
        context: &Context,
        rng: &mut R,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Option<EntityId<S::Entity>> {
        let group = self.group_of(person, setting)?;
        self.sample_contact_in_group(context, rng, person, setting, group)
    }

    fn sample_contact_in_group<R: Rng>(
        &self,
        context: &Context,
        rng: &mut R,
        person: EntityId<S::Entity>,
        setting: S,
        group: u32,
    ) -> Option<EntityId<S::Entity>> {
        if self.is_population_group(setting, group) {
            let population = context.get_entity_count::<S::Entity>();
            if self.population_group_size(setting, population) <= 1 {
                return None;
            }
            // Redraw anyone who left for a list group. Someone else is in the
            // population group, so this ends.
            loop {
                let contact = context
                    .query(S::Entity::default())
                    .sample_entity_excluding(rng, person)?;
                if self.member(contact, setting).group == NO_GROUP {
                    return Some(contact);
                }
            }
        } else {
            sample_single_excluding(
                rng,
                self.groups[group as usize].active_members(),
                person.0 as u32,
            )
            .map(|&i| EntityId::new(i as usize))
        }
    }
}

/// The kind a uniform draw `u` in `[0, 1)` lands on, in proportion to
/// `weights`; `None` if all are 0.
fn draw_setting<S: SettingKind>(weights: &[f64; MAX_SETTINGS], u: f64) -> Option<S> {
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return None;
    }
    let mut acc = 0.0;
    let mut last = None;
    for (index, &w) in weights.iter().enumerate() {
        if w > 0.0 {
            acc += w;
            last = Some(S::from_index(index));
            if u * total < acc {
                return last;
            }
        }
    }
    last
}

/// Setting membership, itineraries and the quantities the transmission loop
/// needs from them. Methods with no setting or group argument take `S` as a
/// type parameter (`context.sample_setting::<Setting>(person)`).
pub trait SettingsExt:
    ContextBase + ContextRandomExt + ContextEntitiesExt + AsRef<Context>
{
    /// Add a kind of setting called `name` with density exponent `alpha`.
    /// Kinds can be added at any time, up to [`MAX_SETTINGS`].
    ///
    /// ```
    /// # use ixa::core_epi::SettingsExt;
    /// # use ixa::prelude::*;
    /// # define_entity!(Person);
    /// ixa::define_settings!(Place for Person);
    /// let mut context = Context::new();
    /// let household = context.add_setting_kind::<Place>("household", 1.0);
    /// let person = context.add_entity(Person).unwrap();
    /// let home = context.create_setting_group(household);
    /// context.add_setting_member(home, person);
    /// assert_eq!(context.setting_kind_by_name::<Place>("household"), Some(household));
    /// assert_eq!(context.setting_name(household), "household");
    /// ```
    ///
    /// # Panics
    ///
    /// If `alpha` is negative or not finite, the name is taken, or there are
    /// already [`MAX_SETTINGS`] kinds.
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
            store.groups.iter().all(|group| group.kind != kind_index),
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

    /// Create an empty group of `setting`.
    ///
    /// # Panics
    ///
    /// If `setting` was declared in `define_settings!` and has no alpha yet.
    fn create_setting_group<S: SettingKind>(&mut self, setting: S) -> SettingGroupId<S> {
        let store = S::store_mut(self);
        let kind = &store.kinds[setting.index()];
        assert!(
            kind.alpha.is_some(),
            "setting {} has no alpha: call `set_setting_alpha` before creating its groups",
            kind.name
        );
        store.groups.push(Group {
            kind: setting.index(),
            members: SmallVec::new(),
            active: 0,
            max_size: 0,
            cached_multipliers: Cell::new(None),
            region: None,
        });
        SettingGroupId::new(u32::try_from(store.groups.len() - 1).expect("too many setting groups"))
    }

    /// Set the region `group` is located in, at any level. Modifiers set
    /// with [`in_regions`](crate::core_epi::TransmissionModifier::in_regions)
    /// then cover attempts in it.
    fn set_setting_group_region<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        region: RegionId,
    ) {
        let store = S::store(self);
        let entry = &store.groups[group.index as usize];
        let old_region = entry.region;
        if old_region == Some(region) {
            return;
        }
        let setting_index = entry.kind;
        let mut old_ancestors: SmallVec<[RegionId; 8]> = SmallVec::new();
        let mut cursor = old_region;
        while let Some(ancestor) = cursor {
            old_ancestors.push(ancestor);
            cursor = self.as_ref().region_parent(ancestor);
        }
        let mut new_ancestors: SmallVec<[RegionId; 8]> = SmallVec::new();
        let mut cursor = Some(region);
        while let Some(ancestor) = cursor {
            new_ancestors.push(ancestor);
            cursor = self.as_ref().region_parent(ancestor);
        }
        let store = S::store_mut(self);
        store.groups[group.index as usize].region = Some(region);
        for ancestor in old_ancestors {
            if let Some(list) = store.groups_by_region.get_mut(&(setting_index, ancestor)) {
                if let Some(pos) = list.iter().position(|&id| id == group) {
                    list.swap_remove(pos);
                }
            }
        }
        for ancestor in new_ancestors {
            store
                .groups_by_region
                .entry((setting_index, ancestor))
                .or_default()
                .push(group);
        }
    }

    /// The region `group` was given, if any.
    fn setting_group_region<S: SettingKind>(&self, group: SettingGroupId<S>) -> Option<RegionId> {
        S::store(self).groups[group.index as usize].region
    }

    /// Every group of `setting` located in `region` or inside it.
    fn setting_groups_in_region<S: SettingKind>(
        &self,
        setting: S,
        region: RegionId,
    ) -> &[SettingGroupId<S>] {
        S::store(self)
            .groups_by_region
            .get(&(setting.index(), region))
            .map_or(&[], Vec::as_slice)
    }

    /// The group of `setting` with external `key`, created on first use. Use
    /// one key type per kind; keys are compared by hash.
    ///
    /// ```
    /// # use ixa::core_epi::SettingsExt;
    /// # use ixa::prelude::*;
    /// # define_entity!(Person);
    /// # ixa::define_settings!(Setting for Person);
    /// # let mut context = Context::new();
    /// # let household_kind = context.add_setting_kind::<Setting>("household", 1.0);
    /// let line_list = "person_id,household_id\n1,HH001\n2,HH001\n3,HH002\n";
    /// let mut people = Vec::new();
    /// for row in csv::Reader::from_reader(line_list.as_bytes()).records() {
    ///     let row = row.unwrap();
    ///     let person = context.add_entity(Person).unwrap();
    ///     let household = context.setting_group_for_key(household_kind, &row[1]);
    ///     context.add_setting_member(household, person);
    ///     people.push(person);
    /// }
    /// assert_eq!(context.setting_group_size(people[0], household_kind), 2);
    /// assert_eq!(context.setting_group_size(people[2], household_kind), 1);
    /// ```
    fn setting_group_for_key<S: SettingKind>(
        &mut self,
        setting: S,
        key: impl Hash,
    ) -> SettingGroupId<S> {
        let hash = one_shot_128(&key);
        if let Some(&index) = S::store(self).kinds[setting.index()].keys.get(&hash) {
            return SettingGroupId::new(index);
        }
        let group = self.create_setting_group(setting);
        S::store_mut(self).kinds[setting.index()]
            .keys
            .insert(hash, group.index);
        group
    }

    /// The group of `setting` with external `key`, created in `region` on
    /// first use. If a group for `key` already exists, returns it without
    /// changing its region.
    fn setting_group_for_key_in_region<S: SettingKind>(
        &mut self,
        setting: S,
        key: impl Hash,
        region: RegionId,
    ) -> SettingGroupId<S> {
        let hash = one_shot_128(&key);
        if let Some(&index) = S::store(self).kinds[setting.index()].keys.get(&hash) {
            return SettingGroupId::new(index);
        }
        let group = self.create_setting_group(setting);
        S::store_mut(self).kinds[setting.index()]
            .keys
            .insert(hash, group.index);
        self.set_setting_group_region(group, region);
        group
    }

    /// Reserve room for `n` more groups of `setting` created by key.
    fn reserve_setting_groups<S: SettingKind>(&mut self, setting: S, n: usize) {
        let store = S::store_mut(self);
        store.kinds[setting.index()].keys.reserve(n);
        store.groups.reserve(n);
    }

    /// Reserve room for `n` more people in the membership table of `S`.
    /// Call after every setting kind has been declared or added.
    fn reserve_setting_members<S: SettingKind>(&mut self, n: usize) {
        let store = S::store_mut(self);
        let stride = store.kinds.len();
        store.memberships.reserve(n * stride);
    }

    /// The group of `setting` created for `key`, if any.
    fn setting_group_by_key<S: SettingKind>(
        &self,
        setting: S,
        key: impl Hash,
    ) -> Option<SettingGroupId<S>> {
        S::store(self).kinds[setting.index()]
            .keys
            .get(&one_shot_128(&key))
            .copied()
            .map(SettingGroupId::new)
    }

    /// Make `setting` a single group that every person is in, with no member
    /// list. Anyone added to another group of this kind leaves it until they
    /// are added back.
    ///
    /// # Panics
    ///
    /// If `setting` already has a population group.
    fn create_population_setting_group<S: SettingKind>(&mut self, setting: S) -> SettingGroupId<S> {
        assert!(
            S::store(self).kinds[setting.index()]
                .population_group
                .is_none(),
            "setting {setting:?} already has a population group"
        );
        let group = self.create_setting_group(setting);
        S::store_mut(self).kinds[setting.index()].population_group = Some(group.index);
        group
    }

    /// Add `person` to `group`, leaving their previous group of that kind.
    /// Adding them to a group they are already in is a no-op. Someone
    /// deactivated in that kind stays inactive in the new group, and if an
    /// active itinerary override gives this kind zero share, the membership
    /// becomes active when the override is cleared or replaced. A population
    /// group has no inactive members, so adding someone to it activates them.
    fn add_setting_member<S: SettingKind>(
        &mut self,
        group: SettingGroupId<S>,
        person: EntityId<S::Entity>,
    ) {
        let store = S::store_mut(self);
        let setting = S::from_index(store.groups[group.index as usize].kind);
        let member = store.member(person, setting);
        if store.is_population_group(setting, group.index) {
            store.clear_all_inactive_for_setting(person, setting);
            if member.group != NO_GROUP {
                store.remove_from_group(person, setting);
                store.kinds[setting.index()].in_list_groups -= 1;
            }
            return;
        }
        if member.group != group.index {
            if member.group != NO_GROUP {
                store.remove_from_group(person, setting);
            } else {
                store.kinds[setting.index()].in_list_groups += 1;
            }
            let target = &mut store.groups[group.index as usize];
            let position = u32::try_from(target.members.len()).expect("setting group too large");
            target
                .members
                .push(u32::try_from(person.0).expect("too many people"));
            target.max_size = target.max_size.max(target.members.len());
            target.invalidate_cache();
            *store.member_mut(person, setting) = Member {
                group: group.index,
                position,
            };
        }
        store.sync_active(person, setting);
    }

    /// Mark `person` inactive in their group of `setting`, so they are not
    /// drawn as a contact there and do not count toward its size until
    /// [`activate_setting_member`](Self::activate_setting_member) is called.
    /// Kept separate from itinerary overrides: deactivating during an override
    /// keeps them inactive after the override is cleared.
    ///
    /// # Panics
    ///
    /// If that is a population group, where members cannot be deactivated.
    fn deactivate_setting_member<S: SettingKind>(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
    ) {
        let store = S::store_mut(self);
        let member = store.member(person, setting);
        assert!(
            member.group != NO_GROUP || store.kinds[setting.index()].population_group.is_none(),
            "cannot deactivate {person:?} in the population group of setting {setting:?}"
        );
        if member.group == NO_GROUP {
            return;
        }
        store.set_inactive(person, setting, true);
        store.sync_active(person, setting);
    }

    /// Mark `person` active again in their group of `setting`. No-op if they
    /// are already active or have no group of that kind. While an itinerary
    /// override gives them no share of `setting` or another modifier key still
    /// holds them inactive, activation takes effect once all clear.
    fn activate_setting_member<S: SettingKind>(&mut self, person: EntityId<S::Entity>, setting: S) {
        let store = S::store_mut(self);
        store.set_inactive(person, setting, false);
        store.sync_active(person, setting);
    }

    /// Mark `person` inactive in their group of `setting` under `modifier`, so
    /// overlapping interventions keyed by different [`ModifierKind`]s do not
    /// prematurely reactivate each other. Idempotent per `modifier`.
    ///
    /// # Panics
    ///
    /// If that is a population group, where members cannot be deactivated.
    fn deactivate_setting_member_for<S: SettingKind, K: ModifierKind>(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        modifier: K,
    ) {
        let store = S::store_mut(self);
        let member = store.member(person, setting);
        assert!(
            member.group != NO_GROUP || store.kinds[setting.index()].population_group.is_none(),
            "cannot deactivate {person:?} in the population group of setting {setting:?}"
        );
        if member.group == NO_GROUP {
            return;
        }
        store.set_inactive_for(person, setting, modifier.key(), true);
        store.sync_active(person, setting);
    }

    /// Clear `modifier`'s deactivation of `person` in `setting`, reactivating
    /// them once no other deactivation or zero-ratio itinerary override holds
    /// them inactive.
    fn activate_setting_member_for<S: SettingKind, K: ModifierKind>(
        &mut self,
        person: EntityId<S::Entity>,
        setting: S,
        modifier: K,
    ) {
        let store = S::store_mut(self);
        store.set_inactive_for(person, setting, modifier.key(), false);
        store.sync_active(person, setting);
    }

    /// Whether `person` is currently an active member of a group of `setting`.
    fn is_setting_member_active<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> bool {
        S::store(self).group_of(person, setting).is_some()
    }

    /// Zero-allocation iterator over all people assigned to `group` (both
    /// active and inactive); for a population group, everyone without a list
    /// group of that kind.
    fn setting_group_members_iter<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
    ) -> SettingGroupMembers<'_, S> {
        let store = S::store(self);
        let record = &store.groups[group.index as usize];
        let setting = S::from_index(record.kind);
        let inner = if store.is_population_group(setting, group.index) {
            SettingGroupMembersInner::Population {
                store,
                setting,
                iter: self.get_entity_iterator::<S::Entity>(),
            }
        } else {
            SettingGroupMembersInner::List(record.members.iter())
        };
        SettingGroupMembers { inner }
    }

    /// Zero-allocation iterator over the currently active people in `group`;
    /// for a population group, everyone without a list group of that kind.
    fn setting_group_active_members_iter<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
    ) -> SettingGroupMembers<'_, S> {
        let store = S::store(self);
        let record = &store.groups[group.index as usize];
        let setting = S::from_index(record.kind);
        let inner = if store.is_population_group(setting, group.index) {
            SettingGroupMembersInner::Population {
                store,
                setting,
                iter: self.get_entity_iterator::<S::Entity>(),
            }
        } else {
            SettingGroupMembersInner::List(record.active_members().iter())
        };
        SettingGroupMembers { inner }
    }

    /// All people assigned to `group` (both active and inactive); for a
    /// population group, everyone without a list group of that kind.
    fn setting_group_members<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
    ) -> Vec<EntityId<S::Entity>> {
        self.setting_group_members_iter(group).collect()
    }

    /// The currently active people in `group`; for a population group,
    /// everyone without a list group of that kind.
    fn setting_group_active_members<S: SettingKind>(
        &self,
        group: SettingGroupId<S>,
    ) -> Vec<EntityId<S::Entity>> {
        self.setting_group_active_members_iter(group).collect()
    }

    /// `person`'s group of `setting`, if they are in one now.
    fn setting_group<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Option<SettingGroupId<S>> {
        S::store(self)
            .group_of(person, setting)
            .map(SettingGroupId::new)
    }

    /// Number of people in `person`'s group of `setting` now; 0 without one.
    fn setting_group_size<S: SettingKind>(&self, person: EntityId<S::Entity>, setting: S) -> usize {
        let store = S::store(self);
        let Some(group) = store.group_of(person, setting) else {
            return 0;
        };
        if store.is_population_group(setting, group) {
            store.population_group_size(setting, self.get_entity_count::<S::Entity>())
        } else {
            store.groups[group as usize].active
        }
    }

    /// Where itineraries come from for everyone without one of their own: an
    /// [`Itinerary`] for all, an [`ItineraryAssignment`], or a closure
    /// `Fn(&Context, EntityId) -> Itinerary` per person.
    fn set_itinerary_assignment<S: SettingKind>(
        &mut self,
        assignment: impl Into<ItineraryAssignment<S>>,
    ) {
        S::store_mut(self).assignment = Some(assignment.into());
    }

    /// `person`'s own itinerary, overriding the assignment. It also marks them
    /// inactive in every list group whose kind it gives no share, until the
    /// override is cleared or replaced. A population group is unaffected.
    fn override_itinerary<S: SettingKind>(
        &mut self,
        person: EntityId<S::Entity>,
        itinerary: Itinerary<S>,
    ) {
        let store = S::store_mut(self);
        store.itineraries.insert(person, itinerary);
        for index in 0..store.kinds.len() {
            store.sync_active(person, S::from_index(index));
        }
    }

    /// Remove `person`'s own itinerary, so the assignment applies again, and
    /// reactivate them in any groups the override had made inactive (unless
    /// explicitly deactivated with
    /// [`deactivate_setting_member`](Self::deactivate_setting_member)).
    fn clear_itinerary_override<S: SettingKind>(&mut self, person: EntityId<S::Entity>) {
        let store = S::store_mut(self);
        if store.itineraries.remove(person).is_none() {
            return;
        }
        for index in 0..store.kinds.len() {
            store.sync_active(person, S::from_index(index));
        }
    }

    /// `person`'s itinerary now: their override or assignment, with any active
    /// itinerary modifiers applied, else `None`.
    fn itinerary<S: SettingKind>(&self, person: EntityId<S::Entity>) -> Option<Itinerary<S>> {
        S::store(self).itinerary(self.as_ref(), person)
    }

    /// Set what `modifier` redirects in the [`Itinerary`] of everyone whose
    /// properties equal `target` (`with!(Person, AcceptsClosure(true))`, or
    /// `with!(Person)` for everyone), within the regions and time window
    /// `effect` names. Setting an empty [`ItineraryModifier`] clears that
    /// entry.
    fn set_itinerary_modifier_for<
        S: SettingKind,
        K: ModifierKind,
        T: PropertyList<S::Entity> + Eq + Hash,
    >(
        &mut self,
        target: EntityPropertyTuple<S::Entity, T>,
        modifier: K,
        effect: ItineraryModifier<S>,
    ) {
        let context: &Context = self.as_ref();
        let levels: SmallVec<[usize; 8]> = effect
            .regions()
            .iter()
            .map(|&region| region_depth(context, region))
            .collect();
        S::store_mut(self).itinerary_modifiers.set(
            modifier.key(),
            target.into_inner(),
            effect,
            &levels,
        );
    }

    /// Clear every itinerary modifier entry of `modifier` for setting type
    /// `S`, across all property targets and regions.
    fn clear_itinerary_modifier<S: SettingKind, K: ModifierKind>(&mut self, modifier: K) {
        S::store_mut(self)
            .itinerary_modifiers
            .clear_kind(modifier.key());
    }

    /// Factor on `person`'s intrinsic infectiousness for an attempt in
    /// `setting`: their group's current multiplier, 0 without a group.
    fn setting_multiplier<S: SettingKind>(&self, person: EntityId<S::Entity>, setting: S) -> f64 {
        let population = self.get_entity_count::<S::Entity>();
        S::store(self)
            .current_multiplier(person, setting, population)
            .unwrap_or(0.0)
    }

    /// Current density multiplier `(n - 1)^alpha` of `group`.
    fn setting_group_multiplier<S: SettingKind>(&self, group: SettingGroupId<S>) -> f64 {
        let store = S::store(self);
        let setting = S::from_index(store.groups[group.index as usize].kind);
        let population = self.get_entity_count::<S::Entity>();
        store
            .group_multipliers(group.index, setting, population)
            .current
    }

    /// Factor on `person`'s intrinsic infectiousness now, over all their
    /// settings: the itinerary weighted average of their groups' multipliers;
    /// 0 without an itinerary or any group.
    fn current_setting_multiplier<S: SettingKind>(&self, person: EntityId<S::Entity>) -> f64 {
        let store = S::store(self);
        let Some(itinerary) = store.itinerary_for_sampling(self.as_ref(), person) else {
            return 0.0;
        };
        let population = self.get_entity_count::<S::Entity>();
        let (mut weighted, mut ratio_sum) = (0.0, 0.0);
        for (setting, ratio) in itinerary.entries() {
            if let Some(current) = store.current_multiplier(person, setting, population) {
                weighted += ratio * current;
                ratio_sum += ratio;
            }
        }
        if ratio_sum > 0.0 {
            weighted / ratio_sum
        } else {
            0.0
        }
    }

    /// Upper bound on `person`'s multiplier in any setting: the largest any
    /// of their groups has ever had, regardless of itinerary and including
    /// groups they are currently inactive in. Call
    /// [`reforecast_transmission`](super::TransmissionManager::reforecast_transmission)
    /// when a group exceeds its previous max size, when joining a group, when
    /// reactivating in a group that grew while inactive, or when a population
    /// group grows (see the `core_epi` topic in the book).
    fn max_setting_multiplier<S: SettingKind>(&self, person: EntityId<S::Entity>) -> f64 {
        let store = S::store(self);
        let population = self.get_entity_count::<S::Entity>();
        let mut max_multiplier = 0.0_f64;
        for index in 0..store.kinds.len() {
            let setting = S::from_index(index);
            if let Some(group) = store.remembered_group_of(person, setting) {
                let largest = store.group_multipliers(group, setting, population).largest;
                max_multiplier = max_multiplier.max(largest);
            }
        }
        max_multiplier
    }

    /// Draw where an attempt by `person` happens: by itinerary ratio over the
    /// kinds they are in a group of. `None` without an itinerary or any group.
    fn sample_setting<S: SettingKind>(&self, person: EntityId<S::Entity>) -> Option<S> {
        let store = S::store(self);
        let itinerary = store.itinerary_for_sampling(self.as_ref(), person)?;
        let mut ratios = [0.0; MAX_SETTINGS];
        for (setting, ratio) in itinerary.entries() {
            if store.group_of(person, setting).is_some() {
                ratios[setting.index()] = ratio;
            }
        }
        self.sample(CoreEpiSettingsRng, |rng| {
            draw_setting(&ratios, rng.random())
        })
    }

    /// Draw where an attempt by `person` happens, returning the setting kind,
    /// `person`'s active group in that setting, and that group's current
    /// multiplier in a single store lookup. `None` without an itinerary or any
    /// active group.
    fn sample_setting_with_multiplier<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
    ) -> Option<(S, SettingGroupId<S>, f64)> {
        let store = S::store(self);
        let itinerary = store.itinerary_for_sampling(self.as_ref(), person)?;
        let mut ratios = [0.0; MAX_SETTINGS];
        let mut groups = [NO_GROUP; MAX_SETTINGS];
        for (setting, ratio) in itinerary.entries() {
            if let Some(group) = store.group_of(person, setting) {
                let idx = setting.index();
                ratios[idx] = ratio;
                groups[idx] = group;
            }
        }
        let setting: S = self.sample(CoreEpiSettingsRng, |rng| {
            draw_setting(&ratios, rng.random())
        })?;
        let group = groups[setting.index()];
        let population = self.get_entity_count::<S::Entity>();
        let multiplier = store.group_multipliers(group, setting, population).current;
        Some((setting, SettingGroupId::new(group), multiplier))
    }

    /// Draw where an attempt by `person` happens, given that it happens: by
    /// itinerary ratio times the group's current multiplier. `None` without
    /// an itinerary, or when every multiplier is 0.
    fn sample_setting_by_rate<S: SettingKind>(&self, person: EntityId<S::Entity>) -> Option<S> {
        let store = S::store(self);
        let itinerary = store.itinerary_for_sampling(self.as_ref(), person)?;
        let population = self.get_entity_count::<S::Entity>();
        let mut rates = [0.0; MAX_SETTINGS];
        for (setting, ratio) in itinerary.entries() {
            if let Some(current) = store.current_multiplier(person, setting, population) {
                rates[setting.index()] = ratio * current;
            }
        }
        self.sample(CoreEpiSettingsRng, |rng| draw_setting(&rates, rng.random()))
    }

    /// A random member of `person`'s group of `setting` other than `person`,
    /// or `None` if there is nobody.
    fn sample_setting_contact<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        setting: S,
    ) -> Option<EntityId<S::Entity>> {
        let store = S::store(self);
        self.sample(CoreEpiSettingsRng, |rng| {
            store.sample_contact(self.as_ref(), rng, person, setting)
        })
    }

    /// A random active member of `group` (e.g. from
    /// [`sample_setting_with_multiplier`](Self::sample_setting_with_multiplier)
    /// or [`setting_group`](Self::setting_group)) other than `person`, or `None`
    /// if there is nobody else active in `group`.
    fn sample_setting_group_contact<S: SettingKind>(
        &self,
        person: EntityId<S::Entity>,
        group: SettingGroupId<S>,
    ) -> Option<EntityId<S::Entity>> {
        let store = S::store(self);
        let setting = S::from_index(store.groups[group.index as usize].kind);
        self.sample(CoreEpiSettingsRng, |rng| {
            store.sample_contact_in_group(self.as_ref(), rng, person, setting, group.index)
        })
    }
}

impl SettingsExt for Context {}

#[cfg(test)]
mod tests {
    use super::{
        draw_setting, Itinerary, ItineraryAssignment, SettingGroupId, SettingKind, SettingsExt,
        MAX_SETTINGS,
    };
    use crate::prelude::*;

    define_entity!(Person);

    define_property!(
        enum AgeGroup {
            Child,
            Adult,
        },
        Person,
        default_const = AgeGroup::Adult
    );

    define_settings!(Setting for Person);

    // The kinds `context_with` adds, in order.
    const HOME: Setting = Setting(0);
    const WORK: Setting = Setting(1);
    const COMMUNITY: Setting = Setting(2);

    fn context_with(n: usize) -> (Context, Vec<PersonId>) {
        context_with_work_alpha(n, 0.5)
    }

    fn context_with_work_alpha(n: usize, work_alpha: f64) -> (Context, Vec<PersonId>) {
        let mut context = Context::new();
        context.init_random(7);
        assert_eq!(context.add_setting_kind::<Setting>("Home", 1.0), HOME);
        assert_eq!(
            context.add_setting_kind::<Setting>("Work", work_alpha),
            WORK
        );
        assert_eq!(
            context.add_setting_kind::<Setting>("Community", 0.0),
            COMMUNITY
        );
        let people = (0..n)
            .map(|_| context.add_entity(Person).unwrap())
            .collect();
        (context, people)
    }

    fn home_for_all(context: &mut Context, people: &[PersonId]) -> SettingGroupId<Setting> {
        let home = context.create_setting_group(HOME);
        for &p in people {
            context.add_setting_member(home, p);
        }
        home
    }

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
    fn multiplier_follows_alpha() {
        let (mut context, people) = context_with(4);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        let community = context.create_population_setting_group(COMMUNITY);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(community));
        assert_eq!(context.setting_group_size(people[0], COMMUNITY), 4);
        for (setting, expected) in [(HOME, 3.0), (WORK, 3f64.sqrt()), (COMMUNITY, 1.0)] {
            context.override_itinerary(people[0], Itinerary::new([(setting, 1.0)]));
            assert_eq!(
                context.current_setting_multiplier::<Setting>(people[0]),
                expected
            );
            // The bound covers every kind, whatever the itinerary.
            assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 3.0);
        }
    }

    #[test]
    fn current_multiplier_is_the_itinerary_weighted_average() {
        let (mut context, people) = context_with(3);
        home_for_all(&mut context, &people);
        context.create_population_setting_group(COMMUNITY);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.25), (COMMUNITY, 0.75)]));
        // 0.25 * 2 + 0.75 * 1
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.25
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
    }

    #[test]
    fn no_group_means_no_contacts() {
        let (mut context, people) = context_with(2);
        let home = context.create_setting_group(HOME);
        context.add_setting_member(home, people[0]);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[1]),
            0.0
        );
        assert_eq!(context.sample_setting::<Setting>(people[1]), None);
        assert_eq!(context.sample_setting_contact(people[1], HOME), None);
        // Alone in the group.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            0.0
        );
        assert_eq!(context.sample_setting_contact(people[0], HOME), None);
    }

    #[test]
    fn moving_groups_updates_both_member_lists() {
        let (mut context, people) = context_with(3);
        let a = home_for_all(&mut context, &people);
        let b = context.create_setting_group(HOME);
        context.add_setting_member(b, people[2]);
        context.add_setting_member(b, people[2]);
        assert_eq!(context.setting_group(people[2], HOME), Some(b));
        assert_eq!(context.setting_group(people[0], HOME), Some(a));
        assert_eq!(context.setting_group_size(people[0], HOME), 2);
        assert_eq!(context.setting_group_size(people[2], HOME), 1);
        for _ in 0..20 {
            let contact = context.sample_setting_contact(people[0], HOME).unwrap();
            assert_eq!(contact, people[1]);
        }
    }

    #[test]
    fn removing_members_lowers_the_current_but_not_the_bound() {
        let (mut context, people) = context_with(3);
        let home = home_for_all(&mut context, &people);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);

        context.deactivate_setting_member(people[1], HOME);
        assert_eq!(context.setting_group(people[1], HOME), None);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        assert_eq!(
            context.sample_setting_contact(people[0], HOME),
            Some(people[2])
        );

        // Adding them to the group again does not undo the deactivation.
        context.add_setting_member(home, people[1]);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );

        context.activate_setting_member(people[1], HOME);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            2.0
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
    }

    #[test]
    fn a_deactivated_member_stays_inactive_when_moved_to_another_group() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let first_workplace = context.create_setting_group(WORK);
        let second_workplace = context.create_setting_group(WORK);
        context.add_setting_member(first_workplace, people[0]);
        context.add_setting_member(first_workplace, people[1]);
        context.add_setting_member(second_workplace, people[2]);
        context.add_setting_member(second_workplace, people[3]);

        context.deactivate_setting_member(people[0], WORK);
        context.add_setting_member(second_workplace, people[0]);
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(context.setting_multiplier(people[2], WORK), 1.0);
        assert_eq!(
            context.setting_group_active_members(second_workplace),
            vec![people[2], people[3]]
        );
        assert_eq!(
            context.setting_group_members(second_workplace),
            vec![people[2], people[3], people[0]]
        );

        // Activating puts them in the group they were moved to.
        context.activate_setting_member(people[0], WORK);
        assert_eq!(
            context.setting_group(people[0], WORK),
            Some(second_workplace)
        );
        assert_eq!(context.setting_multiplier(people[2], WORK), 2.0);
        assert_eq!(context.setting_multiplier(people[1], WORK), 0.0);
    }

    #[test]
    fn restore_puts_a_member_back_in_the_remembered_group() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people);
        context.deactivate_setting_member(people[1], HOME);
        context.deactivate_setting_member(people[1], HOME);
        assert_eq!(context.setting_group(people[1], HOME), None);
        assert_eq!(context.setting_group_size(people[0], HOME), 2);
        context.activate_setting_member(people[1], HOME);
        assert_eq!(context.setting_group(people[1], HOME), Some(home));
        assert_eq!(context.setting_group_size(people[0], HOME), 3);
        // Never a member: nothing to restore.
        context.activate_setting_member(people[1], WORK);
        assert_eq!(context.setting_group(people[1], WORK), None);
    }

    #[test]
    fn itinerary_renormalizes_over_the_kinds_a_person_has() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people[..2]);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        // Home has 1 other, work 2: average 1.5.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.5
        );
        // No home: all of the time is at work.
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[2]),
            2.0
        );
        // Removed from work: all at home, while the bound keeps the workplace.
        context.deactivate_setting_member(people[0], WORK);
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            1.0
        );
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        for _ in 0..20 {
            assert_eq!(context.sample_setting::<Setting>(people[0]), Some(HOME));
        }
    }

    #[test]
    fn population_group_samples_anyone_else() {
        let (mut context, people) = context_with(3);
        context.create_population_setting_group(COMMUNITY);
        for _ in 0..20 {
            let contact = context
                .sample_setting_contact(people[0], COMMUNITY)
                .unwrap();
            assert_ne!(contact, people[0]);
        }
    }

    #[test]
    #[should_panic(expected = "population group")]
    fn cannot_leave_a_population_group() {
        let (mut context, people) = context_with(1);
        context.create_population_setting_group(COMMUNITY);
        context.deactivate_setting_member(people[0], COMMUNITY);
    }

    #[test]
    fn itinerary_normalizes() {
        let itinerary = Itinerary::new([(HOME, 2.0), (COMMUNITY, 6.0)]);
        assert_eq!(itinerary.ratio(HOME), 0.25);
        assert_eq!(itinerary.ratio(WORK), 0.0);
        assert_eq!(itinerary.ratio(COMMUNITY), 0.75);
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
        home_for_all(&mut context, &people);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.1), (WORK, 0.9)]));
        // No workplace, so every attempt is at home, even alone there: the
        // multiplier, not the draw, thins it out.
        for _ in 0..20 {
            assert_eq!(context.sample_setting(people[0]), Some(HOME));
        }
        assert_eq!(context.setting_multiplier(people[0], HOME), 0.0);
        assert_eq!(context.setting_multiplier(people[0], WORK), 0.0);
    }

    #[test]
    fn personal_itinerary_overrides_the_assignment() {
        let (mut context, people) = context_with(3);
        home_for_all(&mut context, &people);
        context.create_population_setting_group(COMMUNITY);
        assert_eq!(context.sample_setting::<Setting>(people[0]), None);
        // The bound does not wait for an itinerary.
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);

        context.set_itinerary_assignment(Itinerary::new([(COMMUNITY, 1.0)]));
        context.override_itinerary(people[1], Itinerary::new([(HOME, 1.0)]));
        assert_eq!(context.sample_setting(people[0]), Some(COMMUNITY));
        assert_eq!(context.sample_setting(people[1]), Some(HOME));
        // Both are members at home, so both bounds allow for it.
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    fn an_itinerary_override_takes_the_person_out_of_the_groups_it_drops() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let home = home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(context.setting_group(people[0], HOME), Some(home));
        assert_eq!(context.setting_group_size(people[1], WORK), 2);
        for _ in 0..20 {
            assert_eq!(
                context.sample_setting_contact(people[1], WORK),
                Some(people[2])
            );
        }

        // A second override puts back what the first removed.
        context.override_itinerary(people[0], Itinerary::new([(WORK, 1.0)]));
        assert_eq!(context.setting_group(people[0], WORK), Some(work));
        assert_eq!(context.setting_group(people[0], HOME), None);

        context.clear_itinerary_override::<Setting>(people[0]);
        assert_eq!(context.setting_group(people[0], HOME), Some(home));
        assert_eq!(context.setting_group_size(people[1], WORK), 3);
    }

    #[test]
    fn clearing_an_override_leaves_the_models_own_removals() {
        let (mut context, people) = context_with_work_alpha(2, 1.0);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.deactivate_setting_member(people[0], WORK);
        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        context.clear_itinerary_override::<Setting>(people[0]);
        assert_eq!(context.setting_group(people[0], WORK), None);
    }

    // Three people at home and at work, `people[0]` isolating at home.
    fn isolating_at_home(closed_first: bool) -> (Context, Vec<PersonId>) {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        if closed_first {
            for &p in &people {
                context.deactivate_setting_member(p, WORK);
            }
        }
        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        (context, people)
    }

    #[test]
    fn a_removal_during_an_override_outlasts_it() {
        let (mut context, people) = isolating_at_home(false);
        for &p in &people {
            context.deactivate_setting_member(p, WORK);
        }
        context.clear_itinerary_override::<Setting>(people[0]);
        assert_eq!(context.setting_group(people[0], WORK), None);

        context.activate_setting_member(people[0], WORK);
        assert_eq!(context.setting_group_size(people[0], WORK), 1);
    }

    #[test]
    fn a_restore_during_an_override_waits_for_it_to_clear() {
        let (mut context, people) = isolating_at_home(true);
        for &p in &people {
            context.activate_setting_member(p, WORK);
        }
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(context.setting_group_size(people[1], WORK), 2);

        context.clear_itinerary_override::<Setting>(people[0]);
        assert_eq!(context.setting_group_size(people[0], WORK), 3);
    }

    #[test]
    fn a_restore_during_an_override_that_keeps_the_kind_applies_at_once() {
        let (mut context, people) = isolating_at_home(true);
        context.override_itinerary(people[0], Itinerary::new([(WORK, 1.0)]));
        context.activate_setting_member(people[0], WORK);
        assert_eq!(context.setting_group_size(people[0], WORK), 1);
    }

    #[test]
    fn bound_holds_across_an_itinerary_override_and_its_removal() {
        // Alone at home (multiplier 0), with two others at work (multiplier 2).
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people[..1]);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));

        // Isolated at home: a bound from the current itinerary alone would be
        // 0, ending the transmission loop before isolation does.
        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        let bound = context.max_setting_multiplier::<Setting>(people[0]);
        assert_eq!(bound, 2.0);

        context.clear_itinerary_override::<Setting>(people[0]);
        for _ in 0..50 {
            let setting = context.sample_setting::<Setting>(people[0]).unwrap();
            assert!(context.setting_multiplier(people[0], setting) <= bound);
        }
        assert_eq!(context.max_setting_multiplier::<Setting>(people[0]), bound);
    }

    #[test]
    fn itinerary_assigned_by_property_follows_the_current_value() {
        let (mut context, people) = context_with(2);
        home_for_all(&mut context, &people);
        context.create_population_setting_group(COMMUNITY);
        let child = Itinerary::new([(HOME, 1.0)]);
        let adult = Itinerary::new([(COMMUNITY, 1.0)]);
        context.set_itinerary_assignment(ItineraryAssignment::by_property(move |age: AgeGroup| {
            match age {
                AgeGroup::Child => child,
                AgeGroup::Adult => adult,
            }
        }));
        context.set_property(people[0], AgeGroup::Child);
        assert_eq!(context.sample_setting(people[0]), Some(HOME));
        assert_eq!(context.sample_setting(people[1]), Some(COMMUNITY));
        context.set_property(people[0], AgeGroup::Adult);
        assert_eq!(context.sample_setting(people[0]), Some(COMMUNITY));
    }

    #[test]
    fn itinerary_assigned_individually_by_closure() {
        let (mut context, people) = context_with(2);
        context.create_population_setting_group(COMMUNITY);
        context.set_itinerary_assignment(|_: &Context, _| Itinerary::new([(COMMUNITY, 1.0)]));
        assert_eq!(context.sample_setting(people[1]), Some(COMMUNITY));
    }

    #[test]
    fn contact_needs_someone_else_in_the_setting() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        home_for_all(&mut context, &people);
        let work = context.create_setting_group(WORK);
        context.add_setting_member(work, people[0]);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.5), (WORK, 0.5)]));
        // Alone at work: no contact there, and the multiplier is zero.
        assert_eq!(context.setting_multiplier(people[0], WORK), 0.0);
        assert_eq!(context.sample_setting_contact(people[0], WORK), None);
        assert_eq!(context.setting_multiplier(people[0], HOME), 2.0);
        for _ in 0..20 {
            let contact = context.sample_setting_contact(people[0], HOME).unwrap();
            assert_ne!(contact, people[0]);
        }
        context.deactivate_setting_member(people[0], HOME);
        assert_eq!(context.sample_setting(people[0]), Some(WORK));
        assert_eq!(context.setting_multiplier(people[0], HOME), 0.0);
    }

    #[test]
    fn groups_by_key_are_created_once_per_kind() {
        let (mut context, _) = context_with(0);
        let a = context.setting_group_for_key(HOME, 7u64);
        let b = context.setting_group_for_key(HOME, 8u64);
        assert_ne!(a, b);
        assert_eq!(context.setting_group_for_key(HOME, 7u64), a);
        assert_ne!(context.setting_group_for_key(WORK, 7u64).index, a.index);
        assert_eq!(context.setting_group_by_key(HOME, 8u64), Some(b));
        assert_eq!(context.setting_group_by_key(HOME, 9u64), None);
        // Owned and borrowed strings are the same key.
        let s = context.setting_group_for_key(HOME, "HH1".to_string());
        assert_eq!(context.setting_group_by_key(HOME, "HH1"), Some(s));
    }

    #[test]
    fn a_kind_added_after_members_exist_widens_their_records() {
        // Memberships in all three kinds before the records are widened.
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let home = home_for_all(&mut context, &people[..3]);
        let work = context.create_setting_group(WORK);
        for &person in &people[1..] {
            context.add_setting_member(work, person);
        }
        context.create_population_setting_group(COMMUNITY);
        context.deactivate_setting_member(people[2], WORK);

        let school = context.add_setting_kind::<Setting>("School", 0.0);
        let class = context.create_setting_group(school);
        context.add_setting_member(class, people[0]);
        context.add_setting_member(class, people[3]);

        for &person in &people[..3] {
            assert_eq!(context.setting_group(person, HOME), Some(home));
            assert_eq!(context.setting_multiplier(person, HOME), 2.0);
        }
        assert_eq!(context.setting_group(people[3], HOME), None);
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(context.setting_group(people[1], WORK), Some(work));
        assert_eq!(context.setting_group(people[2], WORK), None);
        assert_eq!(context.setting_group_size(people[0], COMMUNITY), 4);
        assert_eq!(context.setting_group(people[1], school), None);
        assert_eq!(context.setting_group_size(people[3], school), 2);
        assert_eq!(
            context.sample_setting_contact(people[3], school),
            Some(people[0])
        );

        // Positions still line up: deactivate, then restore, after widening.
        context.deactivate_setting_member(people[1], WORK);
        assert_eq!(context.setting_group_active_members(work), vec![people[3]]);
        assert_eq!(context.setting_group_members(work).len(), 3);
        context.activate_setting_member(people[2], WORK);
        context.activate_setting_member(people[1], WORK);
        assert_eq!(
            context.setting_group_active_members(work),
            vec![people[3], people[2], people[1]]
        );
        assert_eq!(context.setting_multiplier(people[1], WORK), 2.0);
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
    #[allow(clippy::cast_precision_loss)]
    fn sample_setting_by_rate_weights_the_ratio_by_the_multiplier() {
        // Home: 3 people, alpha 1, multiplier 2. Work: 5 people, alpha 1,
        // multiplier 4. Ratios 0.6 / 0.4 give rates 1.2 / 1.6.
        let (mut context, people) = context_with_work_alpha(5, 1.0);
        home_for_all(&mut context, &people[..3]);
        let work = context.create_setting_group(WORK);
        for &p in &people {
            context.add_setting_member(work, p);
        }
        context.set_itinerary_assignment(Itinerary::new([(HOME, 0.6), (WORK, 0.4)]));
        let total = context.current_setting_multiplier::<Setting>(people[0]);
        assert!((total - 2.8).abs() < 1e-12);
        assert!(total <= context.max_setting_multiplier::<Setting>(people[0]));

        let draws = 20_000;
        let mut at_home = 0;
        for _ in 0..draws {
            if context.sample_setting_by_rate::<Setting>(people[0]) == Some(HOME) {
                at_home += 1;
            }
        }
        let observed = f64::from(at_home) / f64::from(draws);
        assert!(
            (observed - 1.2 / 2.8).abs() < 0.02,
            "expected about {}, observed {observed}",
            1.2 / 2.8
        );

        // Someone with no group at home is always drawn at work.
        assert_eq!(
            context.sample_setting_by_rate::<Setting>(people[4]),
            Some(WORK)
        );
    }

    #[test]
    fn sample_setting_by_rate_is_none_when_no_setting_has_a_rate() {
        // Alone at home: a ratio but a multiplier of 0.
        let (mut context, people) = context_with(1);
        home_for_all(&mut context, &people);
        assert_eq!(context.sample_setting_by_rate::<Setting>(people[0]), None);
        context.set_itinerary_assignment(Itinerary::new([(HOME, 1.0)]));
        assert_eq!(
            context.current_setting_multiplier::<Setting>(people[0]),
            0.0
        );
        assert_eq!(context.sample_setting_by_rate::<Setting>(people[0]), None);
    }

    #[test]
    fn group_members_lists_all_and_active_members() {
        let (mut context, people) = context_with(4);
        let home = home_for_all(&mut context, &people[..3]);
        context.deactivate_setting_member(people[1], HOME);
        assert_eq!(
            context.setting_group_active_members(home),
            vec![people[0], people[2]]
        );
        assert_eq!(
            context.setting_group_members(home),
            vec![people[0], people[2], people[1]]
        );
        let community = context.create_population_setting_group(COMMUNITY);
        assert_eq!(context.setting_group_members(community), people);
        assert_eq!(context.setting_group_active_members(community), people);
    }

    #[test]
    fn moving_back_to_the_population_group_forgets_the_list_group() {
        let (mut context, people) = context_with(3);
        let everyone = context.create_population_setting_group(COMMUNITY);
        let bubble = context.create_setting_group(COMMUNITY);
        context.add_setting_member(bubble, people[0]);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(bubble));

        context.add_setting_member(everyone, people[0]);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(everyone));
        assert_eq!(context.setting_group_size(people[0], COMMUNITY), 3);
        assert!(context.setting_group_members(bubble).is_empty());
        // Nothing left to restore them to.
        context.activate_setting_member(people[0], COMMUNITY);
        assert_eq!(context.setting_group(people[0], COMMUNITY), Some(everyone));
    }

    #[test]
    fn a_population_group_excludes_people_with_a_list_group() {
        let (mut context, people) = context_with(4);
        let everyone = context.create_population_setting_group(COMMUNITY);
        let bubble = context.create_setting_group(COMMUNITY);
        context.add_setting_member(bubble, people[0]);
        context.add_setting_member(bubble, people[1]);
        // Removed from the bubble, they are still not in the community.
        context.deactivate_setting_member(people[1], COMMUNITY);

        assert_eq!(context.setting_group_size(people[2], COMMUNITY), 2);
        assert_eq!(
            context.setting_group_members(everyone),
            vec![people[2], people[3]]
        );
        for _ in 0..50 {
            assert_eq!(
                context.sample_setting_contact(people[2], COMMUNITY),
                Some(people[3])
            );
        }

        // Alone in the community once the last other person leaves it.
        context.add_setting_member(bubble, people[3]);
        assert_eq!(context.setting_group_size(people[2], COMMUNITY), 1);
        assert_eq!(context.sample_setting_contact(people[2], COMMUNITY), None);
        assert_eq!(context.setting_multiplier(people[2], COMMUNITY), 0.0);

        // Back in: the bubble forgets them and the community counts them.
        context.add_setting_member(everyone, people[1]);
        assert_eq!(context.setting_group_size(people[2], COMMUNITY), 2);
        assert_eq!(
            context.sample_setting_contact(people[2], COMMUNITY),
            Some(people[1])
        );
        // Someone new is in the community from the start.
        context.add_entity(Person).unwrap();
        assert_eq!(context.setting_group_size(people[2], COMMUNITY), 3);
    }

    #[test]
    #[should_panic(expected = "already has a population group")]
    fn a_kind_has_one_population_group() {
        let (mut context, _) = context_with(1);
        context.create_population_setting_group(COMMUNITY);
        context.create_population_setting_group(COMMUNITY);
    }

    #[test]
    fn someone_alone_in_a_group_has_no_multiplier_whatever_alpha() {
        let (mut context, people) = context_with(1);
        let alone = context.create_setting_group(COMMUNITY);
        context.add_setting_member(alone, people[0]);
        assert_eq!(context.setting_multiplier(people[0], COMMUNITY), 0.0);
        home_for_all(&mut context, &people);
        assert_eq!(context.setting_multiplier(people[0], HOME), 0.0);
    }

    #[test]
    fn adding_member_during_excluding_override_defers_activation_and_updates_max_size() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        let home = home_for_all(&mut context, &people[..2]);
        let work_a = context.create_setting_group(WORK);
        let work_b = context.create_setting_group(WORK);
        context.add_setting_member(work_a, people[0]);
        context.add_setting_member(work_b, people[1]);
        context.add_setting_member(work_b, people[2]);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 1.0);

        // Isolate p0 at home (WORK share is 0).
        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        assert_eq!(context.setting_group(people[0], HOME), Some(home));
        assert_eq!(context.setting_group(people[0], WORK), None);

        // Reassign p0 to work_b while isolating: stays inactive in work_b,
        // but work_b's max_size already accounts for p0's eventual return.
        context.add_setting_member(work_b, people[0]);
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(
            context.setting_group_active_members(work_b),
            vec![people[1], people[2]]
        );
        assert_eq!(
            context.setting_group_members(work_b),
            vec![people[1], people[2], people[0]]
        );
        assert_eq!(context.setting_multiplier(people[1], WORK), 1.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);

        // Clearing the override activates p0 in work_b (not work_a) without
        // pushing work_b past its recorded max_size.
        context.clear_itinerary_override::<Setting>(people[0]);
        assert_eq!(context.setting_group(people[0], WORK), Some(work_b));
        assert_eq!(
            context.setting_group_active_members(work_b),
            vec![people[1], people[2], people[0]]
        );
        assert_eq!(context.setting_multiplier(people[1], WORK), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    fn replacing_override_does_not_inflate_max_size_for_still_excluded_kind() {
        let (mut context, people) = context_with_work_alpha(4, 1.0);
        home_for_all(&mut context, &people[..2]);
        context.create_population_setting_group(COMMUNITY);
        let work = context.create_setting_group(WORK);
        for &p in &people[..3] {
            context.add_setting_member(work, p);
        }
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);

        // Exclude p0 from work, then replace with another override that still excludes work.
        context.override_itinerary(people[0], Itinerary::new([(HOME, 1.0)]));
        context.override_itinerary(people[0], Itinerary::new([(COMMUNITY, 1.0)]));
        assert_eq!(context.setting_group(people[0], WORK), None);
        assert_eq!(
            context.setting_group_active_members(work),
            vec![people[2], people[1]]
        );
        assert_eq!(context.setting_group_members(work).len(), 3);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
    }

    #[test]
    fn reactivating_member_after_new_member_joined_stays_within_max_size() {
        let (mut context, people) = context_with_work_alpha(3, 1.0);
        let work = context.create_setting_group(WORK);
        context.add_setting_member(work, people[0]);
        context.add_setting_member(work, people[1]);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 1.0);

        context.deactivate_setting_member(people[0], WORK);
        // Adding p2 increases assigned count to 3, so max_size updates now.
        context.add_setting_member(work, people[2]);
        assert_eq!(context.setting_multiplier(people[1], WORK), 1.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);

        // Reactivating p0 brings active size to 3, already covered by max_size.
        context.activate_setting_member(people[0], WORK);
        assert_eq!(context.setting_multiplier(people[1], WORK), 2.0);
        assert_eq!(context.max_setting_multiplier::<Setting>(people[1]), 2.0);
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
        let house = context.create_setting_group(Place::House);
        for &person in &people {
            context.add_setting_member(house, person);
        }
        context.create_population_setting_group(Place::Town);
        context.set_itinerary_assignment(Itinerary::new([(Place::House, 0.5), (Place::Town, 0.5)]));

        assert_eq!(context.setting_multiplier(people[0], Place::House), 2.0);
        assert_eq!(context.setting_multiplier(people[0], Place::Town), 1.0);
        // Office has no alpha and no groups, so it takes no part.
        assert_eq!(context.setting_multiplier(people[0], Place::Office), 0.0);
        assert_eq!(context.current_setting_multiplier::<Place>(people[0]), 1.5);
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
        let house = context.create_setting_group(Place::House);
        for &person in &people {
            context.add_setting_member(house, person);
        }
        assert_eq!(context.setting_multiplier(people[0], Place::House), 1.0);
    }

    #[test]
    #[should_panic(expected = "setting office has no alpha")]
    fn a_declared_kind_needs_an_alpha_before_its_first_group() {
        let mut context = Context::new();
        context.create_setting_group(Place::Office);
    }

    #[test]
    #[should_panic(expected = "alpha of setting House cannot be set once it has groups")]
    fn alpha_cannot_be_set_once_a_kind_has_groups() {
        let mut context = Context::new();
        context.set_setting_alpha(Place::House, 1.0);
        context.create_setting_group(Place::House);
        context.set_setting_alpha(Place::House, 0.5);
    }
}
