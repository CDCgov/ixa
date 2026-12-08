use std::any::{Any, TypeId};
use std::marker::PhantomData;
use std::ops::{Bound, RangeBounds};

use smallvec::SmallVec;

use crate::core_epi::modifier_kinds::{
    ActiveModifiers, ClearModifier, ClearModifierTarget, ClearPolicy, ClearPolicyTarget, Combine,
    ModifierGroupKey, ModifierGroupSpec, ModifierHandle, ModifierKey, ModifierKind,
    PersonModifierRef, PolicyHandle, PolicyRef,
};
use crate::core_epi::rate::{AnyInfectionRate, InvertibleRate, TransformedInvertibleRateFn};
use crate::core_epi::transmission_modifier::{Condition, Factor, TransmissionModifier};
use crate::data_structures::entity_map::EntityMap;
use crate::entity::{Entity, EntityId};
use crate::{Context, ContextBase, HashMap, IxaEvent};

/// Which rate function a person was assigned: an index into the loaded
/// library of shared curves, or one of their own.
#[derive(Clone, Debug)]
pub enum RateAssignment {
    /// Index into the library loaded with
    /// [`load_infectiousness_rate_library`](InfectionManager::load_infectiousness_rate_library).
    Library(usize),
    /// Boxed so a record is not sized for an empirical curve.
    Own(Box<AnyInfectionRate>),
}

impl RateAssignment {
    /// A rate function of the person's own.
    pub fn own(rate_fn: impl Into<AnyInfectionRate>) -> Self {
        Self::Own(Box::new(rate_fn.into()))
    }
}

impl<R: Into<AnyInfectionRate>> From<R> for RateAssignment {
    fn from(rate_fn: R) -> Self {
        Self::own(rate_fn)
    }
}

/// An infection that a reinfection replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct PastInfection<D> {
    /// When it began.
    pub time: f64,
    /// When its infectiousness ended: when its rate function ran out, or at
    /// the reinfection if that came first.
    pub infectiousness_end: f64,
    pub details: D,
}

/// Emitted when a person is assigned a rate function by model `M`, i.e.
/// their infectiousness with it begins.
#[derive(IxaEvent)]
pub struct InfectiousnessAssignedEvent<M: 'static>
where
    Context: InfectionManager<M>,
{
    pub person: EntityId<<Context as InfectionManager<M>>::Entity>,
    model: PhantomData<fn() -> M>,
}

impl<M: 'static> std::fmt::Debug for InfectiousnessAssignedEvent<M>
where
    Context: InfectionManager<M>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InfectiousnessAssignedEvent")
            .field("person", &self.person)
            .finish()
    }
}

/// Emitted when a modifier or policy change raises an infected person's
/// infectiousness bound, so the transmission loop can forecast again.
#[derive(IxaEvent)]
pub(super) struct ModifierBoundRaisedEvent<M: 'static, E: Entity> {
    pub(super) person: EntityId<E>,
    model: PhantomData<fn() -> M>,
}

struct ModifierEntry<E: Entity, D, C> {
    key: ModifierKey,
    generation: u32,
    infectiousness: Option<Factor<E, (), C>>,
    susceptibility: Option<Factor<E, D, C>>,
    active: (Bound<f64>, Bound<f64>),
    active_infection: Option<(Bound<f64>, Bound<f64>)>,
    since: f64,
    condition: Option<Condition<E, C>>,
    group: Option<ModifierGroupSpec>,
    priority: i32,
}

impl<E: Entity, D, C> ModifierEntry<E, D, C> {
    fn from_modifier(
        key: ModifierKey,
        generation: u32,
        now: f64,
        effect: TransmissionModifier<E, D, C>,
    ) -> Option<Self> {
        let already_ended = match effect.active.1 {
            Bound::Included(end) => now > end,
            Bound::Excluded(end) => now >= end,
            Bound::Unbounded => false,
        };
        if effect.is_empty() || already_ended {
            return None;
        }
        let since = effect.effective_from(now);
        Some(Self {
            key,
            generation,
            infectiousness: effect.infectiousness,
            susceptibility: effect.susceptibility,
            active: effect.active,
            active_infection: effect.active_infection,
            since,
            condition: effect.condition,
            group: effect.group,
            priority: effect.priority,
        })
    }

    fn infectiousness_bound(&self) -> f64 {
        self.infectiousness
            .as_ref()
            .map_or(1.0, |factor| factor.max().max(1.0))
    }

    fn resolve_elapsed(
        &self,
        now: f64,
        infection_time: impl FnOnce() -> Option<f64>,
    ) -> Option<f64> {
        if !self.active.contains(&now) {
            return None;
        }
        match self.active_infection {
            None => Some(now - self.since),
            Some(inf_range) => {
                let age = now - infection_time()?;
                if !inf_range.contains(&age) {
                    return None;
                }
                let start = match inf_range.0 {
                    Bound::Included(start) | Bound::Excluded(start) => start,
                    Bound::Unbounded => 0.0,
                };
                Some((age - start).max(0.0))
            }
        }
    }

    fn eval_infectiousness(
        &self,
        context: &Context,
        person: EntityId<E>,
        now: f64,
        infection_time: impl FnOnce() -> Option<f64>,
        place: Option<&C>,
    ) -> Option<f64> {
        let factor = self.infectiousness.as_ref()?;
        if place.is_none() && factor.needs_place() {
            return None;
        }
        let elapsed = self.resolve_elapsed(now, infection_time)?;
        if !self
            .condition
            .as_ref()
            .is_none_or(|cond| cond.matches(context, person, place))
        {
            return None;
        }
        factor.eval(context, person, elapsed, &(), place)
    }

    fn eval_susceptibility(
        &self,
        context: &Context,
        person: EntityId<E>,
        now: f64,
        infection_time: impl FnOnce() -> Option<f64>,
        details: &D,
        place: Option<&C>,
    ) -> Option<f64> {
        let factor = self.susceptibility.as_ref()?;
        if place.is_none() && factor.needs_place() {
            return None;
        }
        let elapsed = self.resolve_elapsed(now, infection_time)?;
        if !self
            .condition
            .as_ref()
            .is_none_or(|cond| cond.matches(context, person, place))
        {
            return None;
        }
        factor.eval(context, person, elapsed, details, place)
    }
}

struct PersonModifiers<E: Entity, D, C> {
    entries: SmallVec<[ModifierEntry<E, D, C>; 1]>,
    infectiousness_bound: f64,
    has_infectiousness: bool,
    has_susceptibility: bool,
    has_grouped: bool,
}

impl<E: Entity, D, C> Default for PersonModifiers<E, D, C> {
    fn default() -> Self {
        Self {
            entries: SmallVec::new(),
            infectiousness_bound: 1.0,
            has_infectiousness: false,
            has_susceptibility: false,
            has_grouped: false,
        }
    }
}

impl<E: Entity, D, C> PersonModifiers<E, D, C> {
    fn refresh(&mut self) {
        self.infectiousness_bound = 1.0;
        self.has_infectiousness = false;
        self.has_susceptibility = false;
        self.has_grouped = false;
        for entry in &self.entries {
            if entry.infectiousness.is_some() {
                self.has_infectiousness = true;
                self.infectiousness_bound *= entry.infectiousness_bound();
            }
            if entry.susceptibility.is_some() {
                self.has_susceptibility = true;
            }
            if entry.group.is_some() {
                self.has_grouped = true;
            }
        }
        assert!(
            self.infectiousness_bound.is_finite(),
            "infectiousness modifiers multiply to {}",
            self.infectiousness_bound
        );
    }

    fn set(&mut self, key: ModifierKey, entry: Option<ModifierEntry<E, D, C>>) {
        let position = self.entries.iter().position(|existing| existing.key == key);
        match (position, entry) {
            (Some(pos), Some(new_entry)) => self.entries[pos] = new_entry,
            (None, Some(new_entry)) => self.entries.push(new_entry),
            (Some(pos), None) => {
                self.entries.swap_remove(pos);
            }
            (None, None) => return,
        }
        self.refresh();
    }

    fn remove_key(&mut self, key: ModifierKey) -> bool {
        let Some(pos) = self.entries.iter().position(|existing| existing.key == key) else {
            return false;
        };
        self.entries.swap_remove(pos);
        self.refresh();
        true
    }

    fn remove_generation(&mut self, key: ModifierKey, generation: u32) -> bool {
        let Some(pos) = self
            .entries
            .iter()
            .position(|existing| existing.key == key && existing.generation == generation)
        else {
            return false;
        };
        self.entries.swap_remove(pos);
        self.refresh();
        true
    }
}

struct Assigned<D> {
    rate: RateAssignment,
    details: D,
    infection_time: f64,
    /// How many times the person was infected before this infection.
    infection_count: u32,
    /// Live upper bound on this person's own infectiousness modifiers.
    modifier_bound: f64,
    /// Which forecast of the person's transmission loop is live.
    forecast_generation: u32,
}

/// Everything `core_epi` keeps for one model: its rate library, who is
/// infected with what, per-person modifiers, and population/contextual policies.
struct InfectionState<E: Entity, D, C> {
    library: Vec<AnyInfectionRate>,
    assigned: EntityMap<E, Assigned<D>>,
    past: HashMap<EntityId<E>, Vec<PastInfection<D>>>,
    loop_started: bool,
    person_modifiers: EntityMap<E, Box<PersonModifiers<E, D, C>>>,
    policies: Vec<ModifierEntry<E, D, C>>,
    policy_bound: f64,
    has_infectiousness_policies: bool,
    has_susceptibility_policies: bool,
    has_grouped_policies: bool,
    set_count: u32,
}

impl<E: Entity, D, C> Default for InfectionState<E, D, C> {
    fn default() -> Self {
        Self {
            library: Vec::new(),
            assigned: EntityMap::new(),
            past: HashMap::default(),
            loop_started: false,
            person_modifiers: EntityMap::new(),
            policies: Vec::new(),
            policy_bound: 1.0,
            has_infectiousness_policies: false,
            has_susceptibility_policies: false,
            has_grouped_policies: false,
            set_count: 0,
        }
    }
}

impl<E: Entity, D, C> InfectionState<E, D, C> {
    fn rate_fn<'a>(&'a self, assigned: &'a Assigned<D>) -> &'a AnyInfectionRate {
        match &assigned.rate {
            RateAssignment::Library(index) => &self.library[*index],
            RateAssignment::Own(rate_fn) => rate_fn.as_ref(),
        }
    }

    fn person_bound(&self, person: EntityId<E>) -> f64 {
        self.person_modifiers
            .get(person)
            .map_or(1.0, |modifiers| modifiers.infectiousness_bound)
    }

    fn refresh_policy_flags(&mut self) {
        self.policy_bound = 1.0;
        self.has_infectiousness_policies = false;
        self.has_susceptibility_policies = false;
        self.has_grouped_policies = false;
        for policy in &self.policies {
            if policy.infectiousness.is_some() {
                self.has_infectiousness_policies = true;
                self.policy_bound *= policy.infectiousness_bound();
            }
            if policy.susceptibility.is_some() {
                self.has_susceptibility_policies = true;
            }
            if policy.group.is_some() {
                self.has_grouped_policies = true;
            }
        }
        assert!(
            self.policy_bound.is_finite(),
            "infectiousness policies multiply to {}",
            self.policy_bound
        );
    }

    #[inline]
    fn has_infectiousness_for(&self, person: EntityId<E>) -> bool {
        self.has_infectiousness_policies
            || (!self.person_modifiers.is_empty()
                && self
                    .person_modifiers
                    .get(person)
                    .is_some_and(|modifiers| modifiers.has_infectiousness))
    }

    #[inline]
    fn has_any_susceptibility_modifiers(&self) -> bool {
        self.has_susceptibility_policies || !self.person_modifiers.is_empty()
    }
}

crate::define_data_plugin!(
    InfectionStatePlugin,
    Vec<(TypeId, Box<dyn Any>)>,
    Vec::new()
);

fn state<M: 'static, C: InfectionManager<M>>(
    context: &C,
) -> Option<&InfectionState<C::Entity, C::Details, C::Place>>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let model = TypeId::of::<M>();
    let stores = context.get_data(InfectionStatePlugin);
    let (_, store) = stores.iter().find(|(id, _)| *id == model)?;
    Some(
        store
            .downcast_ref()
            .expect("infection state has the wrong type"),
    )
}

fn state_mut<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
) -> &mut InfectionState<C::Entity, C::Details, C::Place>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let model = TypeId::of::<M>();
    let stores = context.get_data_mut(InfectionStatePlugin);
    let index = match stores.iter().position(|(id, _)| *id == model) {
        Some(index) => index,
        None => {
            stores.push((
                model,
                Box::new(InfectionState::<C::Entity, C::Details, C::Place>::default()),
            ));
            stores.len() - 1
        }
    };
    stores[index]
        .1
        .downcast_mut()
        .expect("infection state has the wrong type")
}

pub(super) fn forecast_generation<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
) -> Option<u32>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    Some(
        state::<M, _>(context)?
            .assigned
            .get(person)?
            .forecast_generation,
    )
}

pub(super) fn start_transmission_loop<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
) -> Option<Vec<EntityId<C::Entity>>>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let state = state_mut::<M, _>(context);
    if state.loop_started {
        return None;
    }
    state.loop_started = true;
    Some(state.assigned.iter().map(|(person, _)| person).collect())
}

pub(super) fn advance_forecast_generation<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
) -> Option<u32>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let assigned = state_mut::<M, _>(context).assigned.get_mut(person)?;
    assigned.forecast_generation = assigned.forecast_generation.wrapping_add(1);
    Some(assigned.forecast_generation)
}

pub(super) fn person_modifier_bound<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    state::<M, _>(context).map_or(1.0, |state| {
        let person_bound = state.assigned.get(person).map_or_else(
            || state.person_bound(person),
            |assigned| assigned.modifier_bound,
        );
        person_bound * state.policy_bound
    })
}

pub(super) struct ProposalState {
    pub(super) generation: u32,
    pub(super) bound: f64,
    pub(super) has_infectiousness_modifiers: bool,
    pub(super) has_any_susceptibility_modifiers: bool,
}

#[inline]
pub(super) fn proposal_state<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
) -> Option<ProposalState>
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let state = state::<M, _>(context)?;
    let assigned = state.assigned.get(person)?;
    Some(ProposalState {
        generation: assigned.forecast_generation,
        bound: assigned.modifier_bound * state.policy_bound,
        has_infectiousness_modifiers: state.has_infectiousness_for(person),
        has_any_susceptibility_modifiers: state.has_any_susceptibility_modifiers(),
    })
}

struct RawModifierEntry {
    key: ModifierKey,
    group: Option<ModifierGroupSpec>,
    priority: i32,
    factor: f64,
}

fn resolve_grouped_entries(raw: &[RawModifierEntry]) -> SmallVec<[(ModifierKey, f64); 4]> {
    let mut resolved: SmallVec<[(ModifierKey, f64); 4]> = SmallVec::new();
    let mut seen_groups: SmallVec<[ModifierGroupKey; 4]> = SmallVec::new();
    for entry in raw {
        let Some(spec) = entry.group else {
            resolved.push((entry.key, entry.factor));
            continue;
        };
        if seen_groups.contains(&spec.key) {
            continue;
        }
        seen_groups.push(spec.key);
        let (winning_key, combined) = match spec.combine {
            Combine::Multiply => (
                entry.key,
                raw.iter()
                    .filter(|other| other.group.is_some_and(|group| group.key == spec.key))
                    .map(|other| other.factor)
                    .product(),
            ),
            Combine::Min => {
                let mut best_key = entry.key;
                let mut best = f64::INFINITY;
                for other in raw {
                    if other.group.is_some_and(|group| group.key == spec.key) && other.factor < best
                    {
                        best = other.factor;
                        best_key = other.key;
                    }
                }
                (best_key, best)
            }
            Combine::Max => {
                let mut best_key = entry.key;
                let mut best = f64::NEG_INFINITY;
                for other in raw {
                    if other.group.is_some_and(|group| group.key == spec.key) && other.factor > best
                    {
                        best = other.factor;
                        best_key = other.key;
                    }
                }
                (best_key, best)
            }
            Combine::HighestPriority => {
                let mut best_key = entry.key;
                let mut best_priority = i32::MIN;
                let mut product = 1.0;
                for other in raw {
                    if other.group.is_some_and(|group| group.key == spec.key) {
                        if other.priority > best_priority {
                            best_priority = other.priority;
                            best_key = other.key;
                            product = other.factor;
                        } else if other.priority == best_priority {
                            product *= other.factor;
                        }
                    }
                }
                (best_key, product)
            }
            Combine::Custom(combine_fn) => {
                let factors: SmallVec<[f64; 8]> = raw
                    .iter()
                    .filter(|other| other.group.is_some_and(|group| group.key == spec.key))
                    .map(|other| other.factor)
                    .collect();
                let value = combine_fn(&factors);
                assert!(
                    value.is_finite() && value >= 0.0,
                    "custom modifier group combiner must return a finite non-negative value, got {value}"
                );
                (entry.key, value)
            }
        };
        resolved.push((winning_key, combined));
    }
    resolved
}

fn collect_modifier_entries<E: Entity, D, C>(
    personal: &[ModifierEntry<E, D, C>],
    policies: &[ModifierEntry<E, D, C>],
    any_grouped: bool,
    mut eval: impl FnMut(&ModifierEntry<E, D, C>) -> Option<f64>,
) -> SmallVec<[(ModifierKey, f64); 4]> {
    if any_grouped {
        let mut raw: SmallVec<[RawModifierEntry; 4]> = SmallVec::new();
        for entry in personal.iter().chain(policies.iter()) {
            if let Some(factor) = eval(entry) {
                raw.push(RawModifierEntry {
                    key: entry.key,
                    group: entry.group,
                    priority: entry.priority,
                    factor,
                });
            }
        }
        if raw.is_empty() {
            SmallVec::new()
        } else {
            resolve_grouped_entries(&raw)
        }
    } else {
        let mut entries: SmallVec<[(ModifierKey, f64); 4]> = SmallVec::new();
        for entry in personal.iter().chain(policies.iter()) {
            if let Some(factor) = eval(entry) {
                entries.push((entry.key, factor));
            }
        }
        entries
    }
}

fn eval_infectiousness<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    place: Option<&C::Place>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let Some(state) = state::<M, _>(context) else {
        return 1.0;
    };
    let personal = if state.person_modifiers.is_empty() {
        None
    } else {
        state
            .person_modifiers
            .get(person)
            .filter(|modifiers| modifiers.has_infectiousness)
    };
    if personal.is_none() && !state.has_infectiousness_policies {
        return 1.0;
    }
    let ctx: &Context = context.as_ref();
    let now = context.get_current_time();
    let infection_time = || {
        state
            .assigned
            .get(person)
            .map(|assigned| assigned.infection_time)
    };
    let any_grouped =
        state.has_grouped_policies || personal.is_some_and(|modifiers| modifiers.has_grouped);
    let personal_entries = personal.map_or(&[][..], |modifiers| modifiers.entries.as_slice());
    let policies = if state.has_infectiousness_policies {
        state.policies.as_slice()
    } else {
        &[]
    };
    let entries = collect_modifier_entries(personal_entries, policies, any_grouped, |entry| {
        entry.eval_infectiousness(ctx, person, now, infection_time, place)
    });
    if entries.is_empty() {
        return 1.0;
    }
    let combined =
        context.combine_infectiousness_modifiers(person, &ActiveModifiers::new(&entries));
    assert!(
        combined.is_finite() && combined >= 0.0,
        "combined infectiousness modifier must be finite and non-negative, got {combined}"
    );
    combined
}

fn eval_susceptibility_modifier<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    details: &C::Details,
    place: Option<&C::Place>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let Some(state) = state::<M, _>(context) else {
        return 1.0;
    };
    let personal = if state.person_modifiers.is_empty() {
        None
    } else {
        state
            .person_modifiers
            .get(person)
            .filter(|modifiers| modifiers.has_susceptibility)
    };
    if personal.is_none() && !state.has_susceptibility_policies {
        return 1.0;
    }
    let ctx: &Context = context.as_ref();
    let now = context.get_current_time();
    let infection_time = || {
        state
            .assigned
            .get(person)
            .map(|assigned| assigned.infection_time)
    };
    let any_grouped =
        state.has_grouped_policies || personal.is_some_and(|modifiers| modifiers.has_grouped);
    let personal_entries = personal.map_or(&[][..], |modifiers| modifiers.entries.as_slice());
    let policies = if state.has_susceptibility_policies {
        state.policies.as_slice()
    } else {
        &[]
    };
    let entries = collect_modifier_entries(personal_entries, policies, any_grouped, |entry| {
        entry.eval_susceptibility(ctx, person, now, infection_time, details, place)
    });
    if entries.is_empty() {
        return 1.0;
    }
    let combined =
        context.combine_susceptibility_modifiers(person, &ActiveModifiers::new(&entries));
    assert!(
        combined.is_finite() && combined >= 0.0,
        "combined susceptibility modifier must be finite and non-negative, got {combined}"
    );
    combined
}

pub(super) fn infectiousness_through<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    place: Option<&C::Place>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    eval_infectiousness::<M, _>(context, person, place)
}

pub(super) fn susceptibility_through<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    infector: Option<EntityId<C::Entity>>,
    details: &C::Details,
    place: Option<&C::Place>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let base = context.base_susceptibility(person, infector, details);
    if base == 0.0 {
        return 0.0;
    }
    base * eval_susceptibility_modifier::<M, _>(context, person, details, place)
}

fn sync_person_bound<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
) where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let now = context.get_current_time();
    let state = state_mut::<M, _>(context);
    let new_bound = state.person_bound(person);
    let Some(assigned) = state.assigned.get_mut(person) else {
        return;
    };
    let raised = new_bound > assigned.modifier_bound;
    assigned.modifier_bound = new_bound;
    if !raised {
        return;
    }
    let assigned = state.assigned.get(person).unwrap();
    if now - assigned.infection_time < state.rate_fn(assigned).duration() {
        context.emit_event(ModifierBoundRaisedEvent::<M, C::Entity> {
            person,
            model: PhantomData,
        });
    }
}

fn notify_all_if_policy_bound_raised<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    old_bound: f64,
) where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
    let now = context.get_current_time();
    let state = state_mut::<M, _>(context);
    if state.policy_bound <= old_bound {
        return;
    }
    let mut infectious = Vec::new();
    for (person, assigned) in state.assigned.iter() {
        if now - assigned.infection_time < state.rate_fn(assigned).duration() {
            infectious.push(person);
        }
    }
    for person in infectious {
        context.emit_event(ModifierBoundRaisedEvent::<M, C::Entity> {
            person,
            model: PhantomData,
        });
    }
}

/// A person's infectiousness over time, susceptibility, per-person modifiers,
/// and population or contact-context policies.
pub trait InfectionManager<M: 'static>: ContextBase + AsRef<Context>
where
    Context:
        InfectionManager<M, Entity = Self::Entity, Details = Self::Details, Place = Self::Place>,
{
    type Entity: Entity;

    /// What an infection carries besides who and when, e.g. a variant or `()`.
    /// Stored with the infection and past infections.
    type Details: Default + Clone + 'static;

    /// Transient metadata about how or where a contact attempt occurred (for
    /// example `(Setting, SettingGroupId)`, a network layer and edge data, a
    /// hybrid enum, or `()`). Passed to modifiers/policies and to
    /// [`on_infected`](Self::on_infected), but not stored on past infections.
    type Place: 'static;

    /// Draw the rate function for `person`, newly infected with `details`.
    fn draw_infectiousness_rate_fn(
        &mut self,
        person: EntityId<Self::Entity>,
        details: &Self::Details,
    ) -> RateAssignment;

    /// Load the shared rate functions that [`RateAssignment::Library`] indexes
    /// into. Call at setup, before anyone is infected.
    fn load_infectiousness_rate_library(&mut self, rate_fns: Vec<AnyInfectionRate>) {
        let state = state_mut::<M, _>(self);
        assert!(
            state.assigned.is_empty(),
            "the infectiousness rate library cannot be loaded once anyone is infected"
        );
        state.library = rate_fns;
    }

    /// Draw and store `person`'s rate function, starting now, and emit
    /// [`InfectiousnessAssignedEvent`].
    fn assign_infectiousness_rate_fn(
        &mut self,
        person: EntityId<Self::Entity>,
        details: Self::Details,
    ) {
        let rate = self.draw_infectiousness_rate_fn(person, &details);
        self.set_infectiousness_rate_fn(person, rate, details);
    }

    /// Store `rate` for `person`, starting now, and emit
    /// [`InfectiousnessAssignedEvent`]. Does not call [`on_infected`](Self::on_infected).
    fn set_infectiousness_rate_fn(
        &mut self,
        person: EntityId<Self::Entity>,
        rate: impl Into<RateAssignment>,
        details: Self::Details,
    ) {
        let rate = rate.into();
        let infection_time = self.get_current_time();
        let state = state_mut::<M, _>(self);
        if let RateAssignment::Library(index) = rate {
            assert!(
                index < state.library.len(),
                "rate function {index} is not in the library of {}: load it with \
                 `load_infectiousness_rate_library` before anyone is infected",
                state.library.len()
            );
        }
        let (infection_count, forecast_generation) =
            state.assigned.get(person).map_or((0, 0), |previous| {
                (
                    previous.infection_count.wrapping_add(1),
                    previous.forecast_generation.wrapping_add(1),
                )
            });
        let modifier_bound = state.person_bound(person);
        let replaced = state.assigned.insert(
            person,
            Assigned {
                rate,
                details,
                infection_time,
                infection_count,
                modifier_bound,
                forecast_generation,
            },
        );
        if let Some(replaced) = replaced {
            let ran_out = replaced.infection_time + state.rate_fn(&replaced).duration();
            state.past.entry(person).or_default().push(PastInfection {
                time: replaced.infection_time,
                infectiousness_end: ran_out.min(infection_time),
                details: replaced.details,
            });
        }
        self.emit_event(InfectiousnessAssignedEvent::<M> {
            person,
            model: PhantomData,
        });
    }

    /// `person`'s rate function, indexed by time since infection.
    fn infectiousness_rate_fn(&self, person: EntityId<Self::Entity>) -> Option<&AnyInfectionRate> {
        let state = state::<M, _>(self)?;
        Some(state.rate_fn(state.assigned.get(person)?))
    }

    /// When `person`'s current infection began.
    fn infection_time(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(state::<M, _>(self)?.assigned.get(person)?.infection_time)
    }

    /// The details of `person`'s current infection.
    fn infection_details(&self, person: EntityId<Self::Entity>) -> Option<&Self::Details> {
        Some(&state::<M, _>(self)?.assigned.get(person)?.details)
    }

    /// How many times `person` has been infected.
    fn infection_count(&self, person: EntityId<Self::Entity>) -> usize {
        state::<M, _>(self)
            .and_then(|state| state.assigned.get(person))
            .map_or(0, |assigned| assigned.infection_count as usize + 1)
    }

    /// The infections `person` had before their current one, oldest first.
    fn past_infections(&self, person: EntityId<Self::Entity>) -> &[PastInfection<Self::Details>] {
        state::<M, _>(self)
            .and_then(|state| state.past.get(&person))
            .map_or(&[], Vec::as_slice)
    }

    /// Time since `person`'s current infection began.
    fn time_since_infection(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.get_current_time() - self.infection_time(person)?)
    }

    /// When `person`'s current rate function runs out.
    fn infectiousness_end_time(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.infection_time(person)? + self.infectiousness_rate_fn(person)?.duration())
    }

    /// Duration of `person`'s current rate function.
    fn infectiousness_duration(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.infectiousness_rate_fn(person)?.duration())
    }

    /// Whether `person` currently has a rate function that has not run out.
    fn is_infectious(&self, person: EntityId<Self::Entity>) -> bool {
        self.infectiousness_end_time(person)
            .is_some_and(|end| self.get_current_time() < end)
    }

    /// `person`'s base rate function now, before modifiers and contact structure.
    fn infectiousness_rate(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        let state = state::<M, _>(self)?;
        let assigned = state.assigned.get(person)?;
        let elapsed = self.get_current_time() - assigned.infection_time;
        Some(state.rate_fn(assigned).rate(elapsed))
    }

    /// `person`'s base rate function indexed by time from now. Modifiers are
    /// applied and bounded automatically by the transmission loop.
    fn majorizing_infectiousness_rate_fn(
        &self,
        person: EntityId<Self::Entity>,
    ) -> TransformedInvertibleRateFn<'_, AnyInfectionRate> {
        let state = state::<M, _>(self).expect("person was never infected");
        let assigned = state
            .assigned
            .get(person)
            .expect("person was never infected");
        TransformedInvertibleRateFn::new(
            state.rate_fn(assigned),
            1.0,
            self.get_current_time() - assigned.infection_time,
        )
    }

    /// Combine active infectiousness modifiers and policies into one factor.
    /// Defaults to multiplying all active factors ([`ActiveModifiers::product`]).
    #[inline]
    fn combine_infectiousness_modifiers(
        &self,
        _person: EntityId<Self::Entity>,
        active: &ActiveModifiers,
    ) -> f64 {
        active.product()
    }

    /// Combine active susceptibility modifiers and policies into one factor.
    /// Defaults to multiplying all active factors ([`ActiveModifiers::product`]).
    #[inline]
    fn combine_susceptibility_modifiers(
        &self,
        _person: EntityId<Self::Entity>,
        active: &ActiveModifiers,
    ) -> f64 {
        active.product()
    }

    /// Set a per-person modifier of `kind` on `person`, replacing any earlier
    /// per-person modifier of `kind` on them. An empty or already-ended
    /// `effect` removes it. Raising `person`'s infectiousness bound above 1.0
    /// only reforecasts `person`.
    fn set_modifier<K: ModifierKind>(
        &mut self,
        person: EntityId<Self::Entity>,
        kind: K,
        effect: TransmissionModifier<Self::Entity, Self::Details, Self::Place>,
    ) -> ModifierHandle {
        let key = kind.key();
        let now = self.get_current_time();
        let state = state_mut::<M, _>(self);
        let generation = state.set_count;
        state.set_count = state.set_count.wrapping_add(1);
        let entry = ModifierEntry::from_modifier(key, generation, now, effect);
        let inserted = entry.is_some();
        if let Some(new_entry) = entry {
            let personal = state
                .person_modifiers
                .get_or_insert_with(person, Default::default);
            personal.set(key, Some(new_entry));
        } else if let Some(personal) = state.person_modifiers.get_mut(person) {
            personal.set(key, None);
            if personal.entries.is_empty() {
                let _ = state.person_modifiers.remove(person);
            }
        }
        sync_person_bound::<M, _>(self, person);
        if inserted {
            ModifierHandle::new(person.0, key, generation)
        } else {
            ModifierHandle::EMPTY
        }
    }

    /// Remove the per-person modifier of `kind` on `person`, if any.
    fn remove_modifier<K: ModifierKind>(&mut self, person: EntityId<Self::Entity>, kind: K) {
        let key = kind.key();
        let state = state_mut::<M, _>(self);
        if let Some(personal) = state.person_modifiers.get_mut(person) {
            personal.remove_key(key);
            if personal.entries.is_empty() {
                let _ = state.person_modifiers.remove(person);
            }
        }
        sync_person_bound::<M, _>(self, person);
    }

    /// Clear per-person modifiers: pass a [`ModifierHandle`] to clear only that
    /// installation, or a [`ModifierKind`] to clear that kind on every person.
    fn clear_modifier(&mut self, target: impl ClearModifier) {
        match target.clear_modifier_target() {
            ClearModifierTarget::Handle(ModifierHandle(None)) => {}
            ClearModifierTarget::Handle(ModifierHandle(Some(PersonModifierRef {
                person,
                key,
                generation,
            }))) => {
                let person_id = EntityId::new(person);
                let state = state_mut::<M, _>(self);
                if let Some(personal) = state.person_modifiers.get_mut(person_id) {
                    if personal.remove_generation(key, generation) && personal.entries.is_empty() {
                        let _ = state.person_modifiers.remove(person_id);
                    }
                }
                sync_person_bound::<M, _>(self, person_id);
            }
            ClearModifierTarget::Kind(key) => {
                let state = state_mut::<M, _>(self);
                let people: Vec<EntityId<Self::Entity>> = state
                    .person_modifiers
                    .iter()
                    .filter(|(_, personal)| personal.entries.iter().any(|entry| entry.key == key))
                    .map(|(person, _)| person)
                    .collect();
                for &person in &people {
                    if let Some(personal) = state.person_modifiers.get_mut(person) {
                        personal.remove_key(key);
                        if personal.entries.is_empty() {
                            let _ = state.person_modifiers.remove(person);
                        }
                    }
                }
                for person in people {
                    sync_person_bound::<M, _>(self, person);
                }
            }
        }
    }

    /// Set a population or contact-context policy of `kind`, replacing any
    /// earlier policy of `kind`. An empty or already-ended `effect` clears it.
    fn set_policy<K: ModifierKind>(
        &mut self,
        kind: K,
        effect: TransmissionModifier<Self::Entity, Self::Details, Self::Place>,
    ) -> PolicyHandle {
        let key = kind.key();
        let now = self.get_current_time();
        let state = state_mut::<M, _>(self);
        let old_bound = state.policy_bound;
        let generation = state.set_count;
        state.set_count = state.set_count.wrapping_add(1);
        let entry = ModifierEntry::from_modifier(key, generation, now, effect);
        let inserted = entry.is_some();
        let position = state
            .policies
            .iter()
            .position(|existing| existing.key == key);
        match (position, entry) {
            (Some(pos), Some(new_entry)) => state.policies[pos] = new_entry,
            (None, Some(new_entry)) => state.policies.push(new_entry),
            (Some(pos), None) => {
                state.policies.swap_remove(pos);
            }
            (None, None) => {}
        }
        state.refresh_policy_flags();
        notify_all_if_policy_bound_raised::<M, _>(self, old_bound);
        if inserted {
            PolicyHandle::new(key, generation)
        } else {
            PolicyHandle::EMPTY
        }
    }

    /// Clear a policy: pass a [`PolicyHandle`] to clear only that installation,
    /// or a [`ModifierKind`] to clear the policy of that kind.
    fn clear_policy(&mut self, target: impl ClearPolicy) {
        let state = state_mut::<M, _>(self);
        let removed =
            match target.clear_policy_target() {
                ClearPolicyTarget::Handle(PolicyHandle(None)) => false,
                ClearPolicyTarget::Handle(PolicyHandle(Some(PolicyRef { key, generation }))) => {
                    if let Some(pos) = state.policies.iter().position(|existing| {
                        existing.key == key && existing.generation == generation
                    }) {
                        state.policies.swap_remove(pos);
                        true
                    } else {
                        false
                    }
                }
                ClearPolicyTarget::Kind(key) => {
                    if let Some(pos) = state
                        .policies
                        .iter()
                        .position(|existing| existing.key == key)
                    {
                        state.policies.swap_remove(pos);
                        true
                    } else {
                        false
                    }
                }
            };
        if removed {
            state.refresh_policy_flags();
        }
    }

    /// Probability that an attempt by `infector` carrying `details` infects
    /// `person`, before modifiers. Defaults to permanent immunity (`1.0` if
    /// never infected, else `0.0`).
    fn base_susceptibility(
        &self,
        person: EntityId<Self::Entity>,
        _infector: Option<EntityId<Self::Entity>>,
        _details: &Self::Details,
    ) -> f64 {
        if self.infection_time(person).is_none() {
            1.0
        } else {
            0.0
        }
    }

    /// Called when `infectee` is infected, after their rate function is
    /// assigned. A seed has `infector = None` and `place = None`.
    fn on_infected(
        &mut self,
        _infector: Option<EntityId<Self::Entity>>,
        _infectee: EntityId<Self::Entity>,
        _details: Self::Details,
        _place: Option<Self::Place>,
    ) {
    }
}

/// Non-overridable readers for combined modifiers and susceptibility, matching
/// what the transmission loop evaluates.
pub trait TransmissibilityExt<M: 'static>: InfectionManager<M>
where
    Context: InfectionManager<
        M,
        Entity = <Self as InfectionManager<M>>::Entity,
        Details = <Self as InfectionManager<M>>::Details,
        Place = <Self as InfectionManager<M>>::Place,
    >,
{
    /// Combined active infectiousness modifiers and policies on `person` that
    /// do not require a place (`1.0` if none).
    fn infectiousness_multiplier(&self, person: EntityId<Self::Entity>) -> f64 {
        eval_infectiousness::<M, _>(self, person, None)
    }

    /// Combined active infectiousness modifiers and policies on `person` for an
    /// attempt with `place`.
    fn infectiousness_multiplier_at(
        &self,
        person: EntityId<Self::Entity>,
        place: &Self::Place,
    ) -> f64 {
        eval_infectiousness::<M, _>(self, person, Some(place))
    }

    /// Upper bound on `person`'s combined infectiousness modifiers and policies.
    fn infectiousness_multiplier_bound(&self, person: EntityId<Self::Entity>) -> f64 {
        person_modifier_bound::<M, _>(self, person)
    }

    /// Combined active susceptibility modifiers and policies on `person` that
    /// do not require a place (`1.0` if none).
    fn susceptibility_multiplier(
        &self,
        person: EntityId<Self::Entity>,
        details: &Self::Details,
    ) -> f64 {
        eval_susceptibility_modifier::<M, _>(self, person, details, None)
    }

    /// Combined active susceptibility modifiers and policies on `person` for an
    /// attempt with `place`.
    fn susceptibility_multiplier_at(
        &self,
        person: EntityId<Self::Entity>,
        details: &Self::Details,
        place: &Self::Place,
    ) -> f64 {
        eval_susceptibility_modifier::<M, _>(self, person, details, Some(place))
    }

    /// Probability that an attempt with no place infects `person`.
    fn susceptibility(
        &self,
        person: EntityId<Self::Entity>,
        infector: Option<EntityId<Self::Entity>>,
        details: &Self::Details,
    ) -> f64 {
        susceptibility_through::<M, _>(self, person, infector, details, None)
    }

    /// Probability that an attempt with `place` infects `person`.
    fn susceptibility_at(
        &self,
        person: EntityId<Self::Entity>,
        infector: Option<EntityId<Self::Entity>>,
        details: &Self::Details,
        place: &Self::Place,
    ) -> f64 {
        susceptibility_through::<M, _>(self, person, infector, details, Some(place))
    }
}

impl<M: 'static, C> TransmissibilityExt<M> for C
where
    C: InfectionManager<M>,
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details, Place = C::Place>,
{
}
