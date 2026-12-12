//! Settings: named kinds of place (household, school, ...) whose instances
//! group people, with a density exponent `alpha` per kind and an itinerary per
//! person saying how their time is split across kinds.
//!
//! Contact rates follow full participation symmetry (generalized proportional
//! mixing): each member `i` contributes their effective normalized share
//! `pi_{i, g}` to a group's effective size `P_g = sum_{m in g} pi_{m, g}`,
//! producing pairwise attempt rate `lambda_0 * pi_{i, g} * pi_{j, g} * P_g^(alpha - 1)`.
//! Member `i`'s multiplier in `g` is `(P_g - pi_{i, g}) * P_g^(alpha - 1)`.
//! Define the kind type with [`define_settings!`](crate::define_settings); the
//! rest is [`SettingsExt`]. The `core_epi` topic in the book covers the two
//! ways a [`TransmissionManager`](super::TransmissionManager) can use them.

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::core_epi::itinerary_modifier::{
    apply_itinerary_modifiers, ClearItineraryPolicy, ClearItineraryPolicyTarget, ItineraryModifier,
    ItineraryModifierEntry, ItineraryModifierHandle, ItineraryPolicyHandle, ItineraryPolicyRef,
    PersonItineraryModifierRef,
};
use crate::core_epi::modifier_kinds::ModifierKind;
use crate::data_structures::entity_map::EntityMap;
use crate::entity::property::Property;
use crate::entity::property_value_store_core::PropertyChangeHook;
use crate::entity::{Entity, EntityId};
use crate::rand::{Rng, RngExt};
use crate::random::sample_single_excluding;
use crate::{define_rng, Context, ContextBase, ContextEntitiesExt, ContextRandomExt, HashMap};

define_rng!(CoreEpiSettingsRng);

/// The most kinds one setting type may have.
pub const MAX_SETTINGS: usize = 8;
const _: () = assert!(MAX_SETTINGS <= u8::BITS as usize);

/// A kind of setting (household, school, ...): a value of the type made by
/// [`define_settings!`](crate::define_settings), either declared there or
/// added at run time with [`add_setting_kind`](SettingsExt::add_setting_kind).
pub trait SettingKind: Copy + Eq + Hash + Debug + 'static {
    /// The entity whose members the groups hold, e.g. the model's `Person`.
    type Entity: Entity;

    /// Per-group data stored with each group instance (defaults to `()`).
    type Data: 'static;

    /// Position among the kinds, in the order they were added.
    fn index(self) -> usize;

    #[doc(hidden)]
    fn from_index(index: usize) -> Self;

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &SettingsStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut SettingsStore<Self>;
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
/// let home = context.create_setting_group(Setting::Household, ());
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
        $crate::define_settings!(@define $vis $name for $entity, (), []);
    };
    ($vis:vis $name:ident for $entity:ty, data = $data:ty) => {
        $crate::define_settings!(@define $vis $name for $entity, $data, []);
    };
    ($vis:vis $name:ident for $entity:ty {
        $($kind:ident $(= $kind_name:literal)?),+ $(,)?
    }) => {
        $crate::define_settings!(
            $vis $name for $entity { $($kind $(= $kind_name)?),+ },
            data = ()
        );
    };
    ($vis:vis $name:ident for $entity:ty {
        $($kind:ident $(= $kind_name:literal)?),+ $(,)?
    }, data = $data:ty) => {
        $crate::define_settings!(
            @define $vis $name for $entity,
            $data,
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
    (@define $vis:vis $name:ident for $entity:ty, $data:ty, [$($kind_name:expr),*]) => {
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
                type Data = $data;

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

/// Compact ID for one instance of a setting kind: a particular household,
/// school, etc.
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
pub(super) type UnsubscribeFn = Box<dyn FnOnce(&mut Context)>;
type PropertySubscribeFn = Box<dyn FnOnce(&mut Context) -> UnsubscribeFn>;

/// Where people's itineraries come from: one for everyone, one per value of a
/// property, or one computed per person.
pub struct ItineraryAssignment<S: SettingKind> {
    assign: Assign<S>,
    subscribe: Option<PropertySubscribeFn>,
}

enum Assign<S: SettingKind> {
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
    /// changes mid-simulation, call [`SettingsExt::set_itinerary_assignment`]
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

    fn resolve(&self, context: &Context, person: EntityId<S::Entity>) -> Itinerary<S> {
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

fn assert_valid_alpha(name: &str, alpha: f64) {
    assert!(
        alpha.is_finite() && alpha >= 0.0,
        "alpha for setting {name} must be finite and non-negative, got {alpha}"
    );
}

/// Position of a member explicitly deactivated via `set_setting_member_active`.
const INACTIVE: u32 = u32::MAX;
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
        position: INACTIVE,
    };

    #[inline]
    fn is_active(self) -> bool {
        self.position < INACTIVE
    }
}

#[derive(Clone, Copy)]
struct ExtraMember {
    kind: u8,
    weight: f64,
    member: Member,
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
struct Participation {
    /// Effective present size `P_g = sum_{m in g} pi_{m, g}`.
    total: f64,
    /// Precomputed `P_g^(alpha - 1)`.
    scale: f64,
    /// Upper bound on `max_{m in g} pi_{m, g}` for O(1) rejection sampling.
    max_share: f64,
    /// Number of active members with positive share (`>= 2` needed for contacts).
    participants: u32,
    /// Number of incremental deltas applied since last full computation.
    deltas: u32,
    /// True if all active participants share the exact same participation weight.
    uniform: bool,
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

struct Kind {
    name: String,
    /// `None` for a declared kind until its alpha is set, which has to
    /// happen before its first group.
    alpha: Option<f64>,
    /// A group everyone is in without an entry in `memberships`.
    population_group: Option<u32>,
    /// Distinct people with at least one list group of this kind, who are
    /// therefore not in the population group.
    in_list_groups: usize,
    /// Entity count when this kind's population group was last cached.
    cached_population: Cell<usize>,
}

struct Group<D> {
    kind: u8,
    /// Whether this group is open. When `false`, its current multiplier is 0
    /// and sampling skips it, while its member list and `max_size` remain
    /// intact so reopening requires no reforecast.
    active: bool,
    /// Active member indices, inline for the small groups most households are.
    members: SmallVec<[u32; 4]>,
    /// Total people assigned to this group (active or inactive).
    assigned: u32,
    /// Largest `assigned` count the group has ever had.
    max_size: u32,
    /// Lazily computed participation summary for full contact symmetry.
    participation: Cell<Option<Participation>>,
    data: D,
}

impl<D> Group<D> {
    fn invalidate_cache(&mut self) {
        self.participation.set(None);
    }

    fn record_assigned(&mut self) {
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
    kinds: Vec<Kind>,
    /// Primary `Member` per person per kind, person-major with stride
    /// `kinds.len()`, so an attempt's lookups across kinds share a cache line.
    memberships: Vec<Member>,
    /// Non-default (`!= 1.0`) weights for primary memberships, kept sparse so
    /// `Member` stays 8 bytes on the hot path.
    primary_weights: HashMap<(u32, u8), f64>,
    /// Additional groups beyond the first for people belonging to multiple
    /// groups of the same kind (for example, a supply teacher at two schools).
    extra_memberships: EntityMap<S::Entity, SmallVec<[ExtraMember; 2]>>,
    groups: Vec<Group<S::Data>>,
    /// Number of currently closed groups; 0 skips per-group `active` checks on
    /// the hot path.
    closed_groups: usize,
    /// Whether any group has cached a `Participation` summary; `false` skips
    /// incremental share snapshotting during bulk population setup.
    any_participation_cached: Cell<bool>,
    /// Simulation time at which cached `Participation` summaries are valid.
    cache_time: Cell<f64>,
    assignment: Option<ItineraryAssignment<S>>,
    /// Unsubscribes the previous `by_property` synchronous hook when replaced.
    unsubscribe_assignment: Option<UnsubscribeFn>,
    /// Composable per-person itinerary modifiers.
    person_modifiers: EntityMap<S::Entity, SmallVec<[ItineraryModifierEntry<S>; 1]>>,
    /// Composable population itinerary policies.
    policies: Vec<ItineraryModifierEntry<S>>,
    /// Monotone generation counter for itinerary modifier and policy installs.
    modifier_set_count: u32,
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

    fn invalidate_all_participation(&self) {
        if self.any_participation_cached.get() {
            for group in &self.groups {
                group.participation.set(None);
            }
            self.any_participation_cached.set(false);
        }
    }

    fn refresh_policy_transition(&self, now: f64) {
        let next = self
            .policies
            .iter()
            .filter_map(|entry| entry.next_transition_after(now))
            .reduce(f64::min)
            .unwrap_or(f64::INFINITY);
        self.next_policy_transition.set(next);
    }

    fn schedule_person_transitions(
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
    fn sync_time_transitions(&self, context: &Context) {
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

    fn set_primary_weight(&mut self, person: EntityId<S::Entity>, setting: S, weight: f64) {
        let key = (person.0 as u32, setting.index() as u8);
        if (weight - 1.0).abs() == 0.0 {
            self.primary_weights.remove(&key);
        } else {
            self.primary_weights.insert(key, weight);
        }
    }

    fn group(&self, index: u32) -> &Group<S::Data> {
        &self.groups[index as usize]
    }

    fn group_mut(&mut self, index: u32) -> &mut Group<S::Data> {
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
            cached_population: Cell::new(0),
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

    /// Every assigned group `person` is in for `setting` (active or inactive,
    /// open or closed).
    fn assigned_groups_of(&self, person: EntityId<S::Entity>, setting: S) -> SmallVec<[u32; 2]> {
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
    fn is_member_active(&self, group_idx: u32, person: EntityId<S::Entity>) -> bool {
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
    fn first_active_group_of(&self, person: EntityId<S::Entity>, setting: S) -> Option<u32> {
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
    fn active_groups_of(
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

    fn active_shares_at(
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

    fn active_shares(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
    ) -> SmallVec<[(u32, f64); 4]> {
        self.active_shares_at(context, person, context.get_current_time())
    }

    /// `person`'s effective normalized time share `pi_{person, group}` in
    /// `group_idx` (of `setting`), or `0.0` if inactive, closed, or no itinerary.
    #[inline]
    fn person_share_in_group(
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
    fn group_participation(&self, context: &Context, setting: S, group_idx: u32) -> Participation {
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

    fn apply_share_deltas(&self, population: usize, before: &[(u32, f64)], after: &[(u32, f64)]) {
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
    fn member_multiplier_from_participation(participation: Participation, my_share: f64) -> f64 {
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

    fn group_largest_multiplier(&self, group: u32, setting: S, population: usize) -> f64 {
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
    fn itinerary(&self, context: &Context, person: EntityId<S::Entity>) -> Option<Itinerary<S>> {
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

    fn activate_in_group(&mut self, person: EntityId<S::Entity>, setting: S, group_idx: u32) {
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
    fn deactivate_in_group(&mut self, person: EntityId<S::Entity>, setting: S, group_idx: u32) {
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
    fn remove_list_membership(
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

    fn sample_contact_in_group<R: Rng>(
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

pub(super) fn before_itinerary_property_change<S: SettingKind>(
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

pub(super) fn after_itinerary_property_change<S: SettingKind>(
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
fn with_person_share_deltas<S: SettingKind, C: SettingsExt, R>(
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

/// Setting membership, itineraries and the quantities the transmission loop
/// needs from them. Methods with no setting or group argument take `S` as a
/// type parameter (`context.sample_setting::<Setting>(person)`).
pub trait SettingsExt:
    ContextBase + ContextRandomExt + ContextEntitiesExt + AsRef<Context> + AsMut<Context>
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
    /// let home = context.create_setting_group(household, ());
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
    /// itineraries, weights, closures, or overrides. Call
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

/// Draw a setting, active open group index, and `person`'s normalized share in
/// that group in a single lookup.
fn sample_setting_with_share<S: SettingKind, C: SettingsExt>(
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
pub(super) fn sample_setting_and_multiplier<S: SettingKind, C: SettingsExt>(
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
/// [`TransmissionManager::sample_setting_attempt`](super::TransmissionManager::sample_setting_attempt).
pub(super) fn sample_setting_by_rate<S: SettingKind, C: SettingsExt>(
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

impl SettingsExt for Context {}

#[cfg(test)]
mod tests {
    use super::{
        draw_setting, sample_setting_by_rate, Itinerary, ItineraryAssignment, ItineraryModifier,
        SettingGroupId, SettingKind, SettingsExt, MAX_SETTINGS,
    };
    use crate::core_epi::Combine;
    use crate::prelude::*;
    use crate::{define_modifier, define_modifier_group};

    define_modifier!(HomeIsolation);
    define_modifier!(Quarantine);
    define_modifier!(Hospitalized);
    define_modifier!(Weekend);
    define_modifier!(StateWfh);
    define_modifier!(CountyWfh);
    define_modifier!(WfhExemption);
    define_modifier!(ChildStayHome);
    define_modifier!(CustomItinerary);
    define_modifier_group!(WfhGroup);
    define_modifier_group!(MinGroup, Combine::Min);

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
        let home = context.create_setting_group(HOME, ());
        for &p in people {
            context.add_setting_member(home, p);
        }
        home
    }

    fn group_effective_size<S: SettingKind>(context: &Context, group: SettingGroupId<S>) -> f64 {
        let store = S::store(context);
        let setting = S::from_index(usize::from(store.group(group.index).kind));
        store
            .group_participation(context, setting, group.index)
            .total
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
    #[should_panic(expected = "population group")]
    fn cannot_leave_a_population_group() {
        let (mut context, people) = context_with(1);
        let community = context.create_population_setting_group(COMMUNITY, ());
        context.set_setting_member_active(community, people[0], false);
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

    define_derived_property!(
        struct IsChild(bool),
        Person,
        [AgeGroup],
        |age| IsChild(age == AgeGroup::Child)
    );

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
                    Some(super::Assign::Individual(_))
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
                let oracle_scale = super::scale_for_effective_size(alpha, oracle_total);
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
}
