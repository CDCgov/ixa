use std::any::{Any, TypeId};
use std::hash::Hash;
use std::marker::PhantomData;
use std::ops::Bound;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::core_epi::group_modifiers::{GroupModifiers, Side};
use crate::core_epi::modifier_kinds::{ActiveModifiers, ModifierKey, ModifierKind};
use crate::core_epi::rate::{AnyInfectionRate, InvertibleRate, TransformedInvertibleRateFn};
use crate::core_epi::regions::{region_depth, region_path, RegionId, NO_PATH};
use crate::core_epi::settings::{region_of_setting, SettingKind};
use crate::core_epi::transmission_modifier::{
    Attempt, Factor, Limits, Scope, Through, TransmissionModifier,
};
use crate::data_structures::entity_map::EntityMap;
use crate::entity::property_list::PropertyList;
use crate::entity::{Entity, EntityId};
use crate::network::Network;
use crate::prelude::*;
use crate::{ContextBase, EntityPropertyTuple, HashMap, IxaEvent};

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

/// Emitted when a modifier change raises an infected person's bound, so the
/// transmission loop can forecast again.
#[derive(IxaEvent)]
pub(super) struct ModifierBoundRaisedEvent<M: 'static, E: Entity> {
    pub(super) person: EntityId<E>,
    model: PhantomData<fn() -> M>,
}

struct Assigned<D> {
    rate: RateAssignment,
    details: D,
    infection_time: f64,
    /// How many times the person was infected before this infection.
    infection_count: u32,
    /// Upper bound on the product of the person's infectiousness modifiers
    /// until it is next refreshed. Kept here so a forecast reads one record.
    modifier_bound: f64,
    /// Which forecast of the person's transmission loop is live: a pending
    /// proposal made under an earlier one is dropped when it fires.
    forecast_generation: u32,
}

/// The attempts a modifier on one person is limited to.
struct AttemptLimits {
    limits: Limits,
    /// Regions the attempt must be located in or inside one of, if any.
    places: Vec<RegionId>,
}

impl AttemptLimits {
    fn covers(&self, attempt: &Attempt) -> bool {
        if !self.limits.covers(attempt.through) {
            return false;
        }
        self.places.is_empty()
            || self
                .places
                .iter()
                .any(|region| attempt.place.contains(&region.index()))
    }
}

struct Modifier<E: Entity, A> {
    key: ModifierKey,
    /// Identifies the `set_modifier` call that installed this entry, so the
    /// end of an earlier schedule does not remove a later one.
    generation: u32,
    /// Whether this modifier ends on reinfection.
    infection_scoped: bool,
    /// Set for a modifier read per attempt, which is not in the general
    /// multipliers and the forecast.
    attempt: Option<Rc<AttemptLimits>>,
    factor: Factor<E, A>,
    /// When it took effect, which its step function or closure counts from.
    since: f64,
}

/// Active modifiers on one person, keyed by modifier kind.
struct Modifiers<E: Entity, A> {
    factors: Vec<Modifier<E, A>>,
    /// Schedules that have not started yet, as `(key, generation)`. Removing
    /// the key cancels them.
    pending: Vec<(ModifierKey, u32)>,
    /// Product of the largest values of the factors that are not read per
    /// attempt.
    bound_product: f64,
    /// How many factors are read per attempt, and whether any of them names
    /// regions.
    attempt_count: usize,
    attempt_places: bool,
}

impl<E: Entity, A> Modifiers<E, A> {
    fn recompute(&mut self) {
        self.bound_product = 1.0;
        self.attempt_count = 0;
        self.attempt_places = false;
        for modifier in &self.factors {
            match &modifier.attempt {
                Some(attempt) => {
                    self.attempt_count += 1;
                    self.attempt_places |= !attempt.places.is_empty();
                }
                None => self.bound_product *= modifier.factor.max(),
            }
        }
    }

    fn entry(map: &mut EntityMap<E, Self>, person: EntityId<E>) -> &mut Self {
        map.get_or_insert_with(person, || Modifiers {
            factors: Vec::new(),
            pending: Vec::new(),
            bound_product: 1.0,
            attempt_count: 0,
            attempt_places: false,
        })
    }

    /// Recompute the cached products after a change, or drop `person`'s
    /// record if nothing is left on it.
    fn refresh(map: &mut EntityMap<E, Self>, person: EntityId<E>) {
        let Some(modifiers) = map.get_mut(person) else {
            return;
        };
        if modifiers.factors.is_empty() && modifiers.pending.is_empty() {
            let _ = map.remove(person);
        } else {
            modifiers.recompute();
        }
    }

    fn set(map: &mut EntityMap<E, Self>, person: EntityId<E>, modifier: Modifier<E, A>) {
        let modifiers = Self::entry(map, person);
        match modifiers
            .factors
            .iter_mut()
            .find(|existing| existing.key == modifier.key)
        {
            Some(existing) => *existing = modifier,
            None => modifiers.factors.push(modifier),
        }
        modifiers.recompute();
    }

    /// Keep only the modifiers on `person` that `keep` accepts.
    fn retain(
        map: &mut EntityMap<E, Self>,
        person: EntityId<E>,
        keep: impl Fn(&Modifier<E, A>) -> bool,
    ) {
        if let Some(modifiers) = map.get_mut(person) {
            modifiers.factors.retain(keep);
        }
        Self::refresh(map, person);
    }

    /// Remove every modifier `key` on `person` and cancel its schedules that
    /// have not started.
    fn remove_key(map: &mut EntityMap<E, Self>, person: EntityId<E>, key: ModifierKey) {
        if let Some(modifiers) = map.get_mut(person) {
            modifiers.factors.retain(|modifier| modifier.key != key);
            modifiers
                .pending
                .retain(|&(pending_key, _)| pending_key != key);
        }
        Self::refresh(map, person);
    }

    /// Cancel any pending schedule of `key` on `person` from before `generation`.
    fn cancel_earlier_pending(
        map: &mut EntityMap<E, Self>,
        person: EntityId<E>,
        key: ModifierKey,
        generation: u32,
    ) {
        if let Some(modifiers) = map.get_mut(person) {
            modifiers.pending.retain(|&(pending_key, pending_gen)| {
                pending_key != key || pending_gen >= generation
            });
        }
        Self::refresh(map, person);
    }

    /// Record that the schedule numbered `generation` will start `key` later.
    fn add_pending(
        map: &mut EntityMap<E, Self>,
        person: EntityId<E>,
        key: ModifierKey,
        generation: u32,
    ) {
        Self::entry(map, person).pending.push((key, generation));
    }

    /// Forget a pending schedule at its start. Returns whether it was still
    /// pending, which it is not after the key was removed.
    fn take_pending(
        map: &mut EntityMap<E, Self>,
        person: EntityId<E>,
        key: ModifierKey,
        generation: u32,
    ) -> bool {
        let Some(modifiers) = map.get_mut(person) else {
            return false;
        };
        let count_before = modifiers.pending.len();
        modifiers
            .pending
            .retain(|&pending| pending != (key, generation));
        let was_pending = modifiers.pending.len() < count_before;
        Self::refresh(map, person);
        was_pending
    }

    /// Whether `person` has an active modifier `key` from a call made after
    /// `generation`.
    fn has_later_generation(
        map: &EntityMap<E, Self>,
        person: EntityId<E>,
        key: ModifierKey,
        generation: u32,
    ) -> bool {
        let Some(modifiers) = map.get(person) else {
            return false;
        };
        modifiers
            .factors
            .iter()
            .any(|modifier| modifier.key == key && modifier.generation > generation)
    }

    /// Upper bound on `person`'s product while their modifiers are unchanged,
    /// and at least one, so that lowering a factor never needs a reforecast.
    fn bound(map: &EntityMap<E, Self>, person: EntityId<E>) -> f64 {
        let Some(modifiers) = map.get(person) else {
            return 1.0;
        };
        let product = modifiers.bound_product;
        assert!(
            product.is_finite(),
            "infectiousness modifiers of {person:?} multiply to {product}"
        );
        product.max(1.0)
    }

    /// Whether `person` has factors read per attempt, and whether any of
    /// them names regions.
    fn attempt_summary(map: &EntityMap<E, Self>, person: EntityId<E>) -> (bool, bool) {
        match map.get(person) {
            Some(modifiers) => (modifiers.attempt_count > 0, modifiers.attempt_places),
            None => (false, false),
        }
    }

    /// Collect `person`'s `(kind, factor)` pairs now into `out`: with an
    /// `attempt` those read per attempt that cover it, without one the
    /// others.
    fn collect(
        map: &EntityMap<E, Self>,
        person: EntityId<E>,
        context: &Context,
        argument: &A,
        attempt: Option<&Attempt>,
        out: &mut SmallVec<[(ModifierKey, f64); 8]>,
    ) {
        let Some(modifiers) = map.get(person) else {
            return;
        };
        if attempt.is_some() && modifiers.attempt_count == 0 {
            return;
        }
        let now = context.get_current_time();
        for modifier in &modifiers.factors {
            let applies = match (&modifier.attempt, attempt) {
                (None, None) => true,
                (Some(limits), Some(attempt)) => limits.covers(attempt),
                _ => false,
            };
            if applies {
                let elapsed = now - modifier.since;
                let value = modifier.factor.at(context, person, elapsed, argument);
                out.push((modifier.key, value));
            }
        }
    }
}

/// Everything `core_epi` keeps for one model: its rate library, who is
/// infected with what, and the modifiers on them.
struct InfectionState<E: Entity, D> {
    library: Vec<AnyInfectionRate>,
    assigned: EntityMap<E, Assigned<D>>,
    /// The infections each reinfected person had before their current one,
    /// oldest first.
    past: HashMap<EntityId<E>, Vec<PastInfection<D>>>,
    /// Infectiousness modifiers. On the person, so they can be set before an
    /// infection and survive reinfection, except those scheduled for one
    /// infection.
    modifiers: EntityMap<E, Modifiers<E, ()>>,
    /// Always on the person.
    susceptibility_modifiers: EntityMap<E, Modifiers<E, D>>,
    /// Number of modifiers scheduled so far, which numbers the next one.
    schedule_count: u32,
    /// Whether `setup_transmission_loop` has run.
    loop_started: bool,
    /// Modifiers set on a query of property values.
    group_modifiers: GroupModifiers<E, D>,
    /// Upper bound on the product of the group
    /// infectiousness modifiers, and at least one. Every forecast is scaled
    /// by it.
    group_bound: f64,
}

impl<E: Entity, D> Default for InfectionState<E, D> {
    fn default() -> Self {
        Self {
            library: Vec::new(),
            assigned: EntityMap::new(),
            past: HashMap::default(),
            modifiers: EntityMap::new(),
            susceptibility_modifiers: EntityMap::new(),
            schedule_count: 0,
            loop_started: false,
            group_modifiers: GroupModifiers::default(),
            group_bound: 1.0,
        }
    }
}

impl<E: Entity, D> InfectionState<E, D> {
    /// The rate function `assigned` points at.
    fn rate_fn<'a>(&'a self, assigned: &'a Assigned<D>) -> &'a AnyInfectionRate {
        match &assigned.rate {
            RateAssignment::Library(index) => &self.library[*index],
            RateAssignment::Own(rate_fn) => rate_fn.as_ref(),
        }
    }
}

// One `InfectionState<E, D>` per model marker `M`, so two pathogens on one
// population keep separate infections. A data plugin cannot be generic, so
// the stores are type-erased; there are only ever a few, so a scan beats a
// hash.
define_data_plugin!(
    InfectionStatePlugin,
    Vec<(TypeId, Box<dyn Any>)>,
    Vec::new()
);

fn state<M: 'static, C: InfectionManager<M>>(
    context: &C,
) -> Option<&InfectionState<C::Entity, C::Details>>
where
    Context: InfectionManager<M, Entity = C::Entity>,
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
) -> &mut InfectionState<C::Entity, C::Details>
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let model = TypeId::of::<M>();
    let stores = context.get_data_mut(InfectionStatePlugin);
    let index = match stores.iter().position(|(id, _)| *id == model) {
        Some(index) => index,
        None => {
            stores.push((
                model,
                Box::new(InfectionState::<C::Entity, C::Details>::default()),
            ));
            stores.len() - 1
        }
    };
    stores[index]
        .1
        .downcast_mut()
        .expect("infection state has the wrong type")
}

/// The live forecast of `person`'s transmission loop; `None` if they were
/// never infected.
pub(super) fn forecast_generation<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
) -> Option<u32>
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    Some(
        state::<M, _>(context)?
            .assigned
            .get(person)?
            .forecast_generation,
    )
}

/// Record that the transmission loop is set up. Returns everyone infected
/// before that, whose loops have not started; `None` if it was set up already.
pub(super) fn start_transmission_loop<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
) -> Option<Vec<EntityId<C::Entity>>>
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let state = state_mut::<M, _>(context);
    if state.loop_started {
        return None;
    }
    state.loop_started = true;
    Some(state.assigned.iter().map(|(person, _)| person).collect())
}

/// Supersede `person`'s pending proposal, returning the new live forecast;
/// `None` if they were never infected.
pub(super) fn advance_forecast_generation<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
) -> Option<u32>
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let assigned = state_mut::<M, _>(context).assigned.get_mut(person)?;
    assigned.forecast_generation = assigned.forecast_generation.wrapping_add(1);
    Some(assigned.forecast_generation)
}

/// The parts of a modifier on one person that are stored with each side.
struct PersonEntry<E: Entity, D> {
    key: ModifierKey,
    generation: u32,
    infection_scoped: bool,
    attempt: Option<Rc<AttemptLimits>>,
    infectiousness: Option<Factor<E, ()>>,
    susceptibility: Option<Factor<E, D>>,
}

/// Install `entry` on `person` from now, replacing any previous entry for
/// its key on both sides, and refresh the infectiousness bound.
fn install_person_modifier<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
    entry: PersonEntry<C::Entity, C::Details>,
) where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let since = context.get_current_time();
    let key = entry.key;
    let state = state_mut::<M, _>(context);
    match entry.infectiousness {
        Some(factor) => Modifiers::set(
            &mut state.modifiers,
            person,
            Modifier {
                key,
                generation: entry.generation,
                infection_scoped: entry.infection_scoped,
                attempt: entry.attempt.clone(),
                factor,
                since,
            },
        ),
        None => Modifiers::retain(&mut state.modifiers, person, |modifier| modifier.key != key),
    }
    match entry.susceptibility {
        Some(factor) => Modifiers::set(
            &mut state.susceptibility_modifiers,
            person,
            Modifier {
                key,
                generation: entry.generation,
                infection_scoped: entry.infection_scoped,
                attempt: entry.attempt,
                factor,
                since,
            },
        ),
        None => Modifiers::retain(&mut state.susceptibility_modifiers, person, |modifier| {
            modifier.key != key
        }),
    }
    refresh_modifier_bound::<M, _>(context, person);
}

/// Which of `person`'s infections is current, from zero; `None` if never
/// infected.
fn infection_index<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
) -> Option<u32>
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    Some(
        state::<M, _>(context)?
            .assigned
            .get(person)?
            .infection_count,
    )
}

/// Recompute `person`'s modifier bound after their infectiousness modifiers
/// changed. A rise makes their pending proposal invalid, so it is announced
/// for the transmission loop to forecast again.
fn refresh_modifier_bound<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
) where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let state = state_mut::<M, _>(context);
    let bound = Modifiers::bound(&state.modifiers, person);
    let Some(assigned) = state.assigned.get_mut(person) else {
        return;
    };
    let raised = bound > assigned.modifier_bound;
    assigned.modifier_bound = bound;
    if raised {
        context.emit_event(ModifierBoundRaisedEvent::<M, C::Entity> {
            person,
            model: PhantomData,
        });
    }
}

fn combine_side<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    side: Side,
    entries: &[(ModifierKey, f64)],
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    if entries.is_empty() {
        return 1.0;
    }
    let active = ActiveModifiers::new(entries);
    let combined = match side {
        Side::Infectiousness => context.combine_infectiousness_modifiers(person, &active),
        Side::Susceptibility => context.combine_susceptibility_modifiers(person, &active),
    };
    debug_assert!(
        combined.is_finite() && combined >= 0.0,
        "combined modifier must be finite and non-negative, got {combined}"
    );
    combined
}

/// Combined value of `side`'s modifiers that are read per attempt, the
/// person's and those set on a query, for an attempt by or on `person`
/// through `through` at `place`.
fn attempt_modifier<M: 'static, C: InfectionManager<M>>(
    context: &C,
    person: EntityId<C::Entity>,
    through: Through,
    place: impl FnOnce(&Context) -> Option<RegionId>,
    side: Side,
    details: Option<&C::Details>,
) -> f64
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let Some(state) = state::<M, _>(context) else {
        return 1.0;
    };
    let (person_has_any, person_has_places) = match side {
        Side::Infectiousness => Modifiers::attempt_summary(&state.modifiers, person),
        Side::Susceptibility => Modifiers::attempt_summary(&state.susceptibility_modifiers, person),
    };
    if !person_has_any && !state.group_modifiers.has_attempt_modifiers(side) {
        return 1.0;
    }
    let ctx: &Context = context.as_ref();
    let place = if person_has_places || state.group_modifiers.has_place_entries() {
        region_path(ctx, place(ctx))
    } else {
        NO_PATH
    };
    let attempt = Attempt { through, place };
    let mut entries = SmallVec::new();
    if person_has_any {
        match (side, details) {
            (Side::Infectiousness, _) => Modifiers::collect(
                &state.modifiers,
                person,
                ctx,
                &(),
                Some(&attempt),
                &mut entries,
            ),
            (Side::Susceptibility, Some(details)) => Modifiers::collect(
                &state.susceptibility_modifiers,
                person,
                ctx,
                details,
                Some(&attempt),
                &mut entries,
            ),
            (Side::Susceptibility, None) => {}
        }
    }
    state
        .group_modifiers
        .collect(ctx, person, side, Some(attempt), details, &mut entries);
    combine_side(context, person, side, &entries)
}

/// Set `effect` under `key` on one person.
fn set_person_modifier<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
    key: ModifierKey,
    effect: TransmissionModifier<C::Entity, C::Details>,
) where
    Context: InfectionManager<M, Entity = C::Entity, Details = C::Details>,
{
    let places = match &effect.scope {
        Scope::Everywhere => Vec::new(),
        Scope::Places(regions) => regions.clone(),
        Scope::Residents(_) => {
            panic!("for_residents_of is for a modifier set on a query, not on one person")
        }
    };
    if effect.is_empty() {
        remove_person_modifier::<M, _>(context, person, key);
        return;
    }
    effect.assert_valid();
    let scheduled_for = if effect.infection_scoped {
        let Some(index) = infection_index::<M, _>(context, person) else {
            return;
        };
        Some(index)
    } else {
        None
    };
    let now = context.get_current_time();
    let (start_bound, end_bound) = effect.active;
    let already_ended = match end_bound {
        Bound::Included(end) => now > end,
        Bound::Excluded(end) => now >= end,
        Bound::Unbounded => false,
    };
    if already_ended {
        remove_person_modifier::<M, _>(context, person, key);
        return;
    }
    let future_start = match start_bound {
        Bound::Included(start) | Bound::Excluded(start) if start > now => Some(start),
        _ => None,
    };
    let end_time = match end_bound {
        Bound::Included(end) | Bound::Excluded(end) => Some(end),
        Bound::Unbounded => None,
    };
    let attempt = effect.is_per_attempt().then(|| {
        Rc::new(AttemptLimits {
            limits: effect.limits,
            places,
        })
    });
    let state = state_mut::<M, _>(context);
    let generation = state.schedule_count;
    state.schedule_count = state.schedule_count.wrapping_add(1);
    let entry = PersonEntry {
        key,
        generation,
        infection_scoped: effect.infection_scoped,
        attempt,
        infectiousness: effect.infectiousness,
        susceptibility: effect.susceptibility,
    };

    if let Some(start) = future_start {
        Modifiers::add_pending(&mut state.modifiers, person, key, generation);
        context.add_passive_plan(start, move |ctx| {
            let state = state_mut::<M, _>(ctx);
            let cancelled = !Modifiers::take_pending(&mut state.modifiers, person, key, generation);
            let superseded =
                Modifiers::has_later_generation(&state.modifiers, person, key, generation)
                    || Modifiers::has_later_generation(
                        &state.susceptibility_modifiers,
                        person,
                        key,
                        generation,
                    );
            if cancelled || superseded {
                return;
            }
            if let Some(expected_infection) = scheduled_for {
                if infection_index::<M, _>(ctx, person) != Some(expected_infection)
                    || !InfectionManager::<M>::is_infectious(ctx, person)
                {
                    return;
                }
            }
            install_person_modifier::<M, _>(ctx, person, entry);
        });
    } else {
        Modifiers::cancel_earlier_pending(&mut state.modifiers, person, key, generation);
        install_person_modifier::<M, _>(context, person, entry);
    }

    if let Some(end) = end_time {
        // Gone already if a reinfection or a later call replaced it.
        context.add_passive_plan(end, move |ctx| {
            let state = state_mut::<M, _>(ctx);
            Modifiers::retain(&mut state.modifiers, person, |entry| {
                entry.key != key || entry.generation != generation
            });
            Modifiers::retain(&mut state.susceptibility_modifiers, person, |entry| {
                entry.key != key || entry.generation != generation
            });
            refresh_modifier_bound::<M, _>(ctx, person);
        });
    }
}

fn remove_person_modifier<M: 'static, C: InfectionManager<M>>(
    context: &mut C,
    person: EntityId<C::Entity>,
    key: ModifierKey,
) where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let state = state_mut::<M, _>(context);
    Modifiers::remove_key(&mut state.modifiers, person, key);
    Modifiers::remove_key(&mut state.susceptibility_modifiers, person, key);
    refresh_modifier_bound::<M, _>(context, person);
}

mod sealed {
    pub trait Sealed {}
}

/// Who a modifier is set on with
/// [`set_modifier`](InfectionManager::set_modifier): one person
/// (`EntityId`), or everyone whose properties equal a query
/// (`with!(Person, WearsMask(true))`, or `with!(Person)` for everyone).
pub trait ModifierTarget<E: Entity>: sealed::Sealed {
    #[doc(hidden)]
    fn set_modifier<M: 'static, C, K: ModifierKind>(
        self,
        context: &mut C,
        modifier: K,
        effect: TransmissionModifier<E, C::Details>,
    ) where
        C: InfectionManager<M, Entity = E>,
        Context: InfectionManager<M, Entity = E, Details = C::Details>;
}

impl<E: Entity> sealed::Sealed for EntityId<E> {}

impl<E: Entity> ModifierTarget<E> for EntityId<E> {
    fn set_modifier<M: 'static, C, K: ModifierKind>(
        self,
        context: &mut C,
        modifier: K,
        effect: TransmissionModifier<E, C::Details>,
    ) where
        C: InfectionManager<M, Entity = E>,
        Context: InfectionManager<M, Entity = E, Details = C::Details>,
    {
        set_person_modifier::<M, C>(context, self, modifier.key(), effect);
    }
}

impl<E: Entity, T> sealed::Sealed for EntityPropertyTuple<E, T> {}

impl<E: Entity, T: PropertyList<E> + Eq + Hash> ModifierTarget<E> for EntityPropertyTuple<E, T> {
    fn set_modifier<M: 'static, C, K: ModifierKind>(
        self,
        context: &mut C,
        modifier: K,
        effect: TransmissionModifier<E, C::Details>,
    ) where
        C: InfectionManager<M, Entity = E>,
        Context: InfectionManager<M, Entity = E, Details = C::Details>,
    {
        let ctx: &Context = (*context).as_ref();
        let regions = match &effect.scope {
            Scope::Everywhere => &[][..],
            Scope::Residents(regions) | Scope::Places(regions) => regions,
        };
        let levels: SmallVec<[usize; 8]> = regions
            .iter()
            .map(|&region| region_depth(ctx, region))
            .collect();
        let now = context.get_current_time();
        state_mut::<M, _>(context).group_modifiers.set(
            modifier.key(),
            self.into_inner(),
            effect,
            &levels,
            now,
        );
        refresh_group_bound::<M, _>(context);
    }
}

/// Recompute the bound on the group infectiousness modifiers after they
/// changed. A rise makes every pending proposal invalid, so it is announced
/// for each person still infectious.
fn refresh_group_bound<M: 'static, C: InfectionManager<M>>(context: &mut C)
where
    Context: InfectionManager<M, Entity = C::Entity>,
{
    let now = context.get_current_time();
    let state = state_mut::<M, _>(context);
    let bound = state.group_modifiers.infectiousness_bound();
    assert!(
        bound.is_finite(),
        "group infectiousness modifiers multiply to {bound}"
    );
    let raised = bound > state.group_bound;
    state.group_bound = bound;
    if !raised {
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

/// A person's infectiousness over time and their susceptibility. `M` is the
/// model's marker type (see [`TransmissionManager`](super::TransmissionManager))
/// and `Entity` the entity that gets infected, e.g. the model's `Person`.
pub trait InfectionManager<M: 'static>: ContextBase + AsRef<Context>
where
    Context: InfectionManager<M, Entity = Self::Entity>,
{
    type Entity: Entity;

    /// What an infection carries besides who and when, e.g. the variant or
    /// the setting it happened in, or `()`. The contact draw makes it, the
    /// contact's susceptibility and rate function can depend on it, and it is
    /// stored with the infection. A seed gets the default unless given one.
    type Details: Default + Clone + 'static;

    /// Draw the rate function for `person`, newly infected with `details`.
    /// [`infection_details`](Self::infection_details) is still their previous
    /// infection's here.
    fn draw_infectiousness_rate_fn(
        &mut self,
        person: EntityId<Self::Entity>,
        details: &Self::Details,
    ) -> RateAssignment;

    /// Load the shared rate functions that [`RateAssignment::Library`] indexes
    /// into. Call at setup, before anyone is infected.
    ///
    /// # Panics
    ///
    /// If anyone has been infected, since their index may no longer fit.
    fn load_infectiousness_rate_library(&mut self, rate_fns: Vec<AnyInfectionRate>) {
        let state = state_mut::<M, _>(self);
        assert!(
            state.assigned.is_empty(),
            "the infectiousness rate library cannot be loaded once anyone is infected"
        );
        state.library = rate_fns;
    }

    /// Draw and store `person`'s rate function, starting now, and emit
    /// [`InfectiousnessAssignedEvent`]. A reinfection replaces the previous
    /// one, which moves to [`past_infections`](Self::past_infections).
    fn assign_infectiousness_rate_fn(
        &mut self,
        person: EntityId<Self::Entity>,
        details: Self::Details,
    ) {
        let rate = self.draw_infectiousness_rate_fn(person, &details);
        self.set_infectiousness_rate_fn(person, rate, details);
    }

    /// As [`assign_infectiousness_rate_fn`](Self::assign_infectiousness_rate_fn)
    /// with a given rate function instead of a drawn one. Neither calls
    /// [`on_infected`](Self::on_infected).
    ///
    /// # Panics
    ///
    /// If `rate` is a library index outside the loaded library.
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
        // A reinfection supersedes the previous infection's pending proposal.
        let (infection_count, forecast_generation) =
            state.assigned.get(person).map_or((0, 0), |previous| {
                (
                    previous.infection_count.wrapping_add(1),
                    previous.forecast_generation.wrapping_add(1),
                )
            });
        // Modifiers scoped to the previous infection end with it.
        Modifiers::retain(&mut state.modifiers, person, |modifier| {
            !modifier.infection_scoped
        });
        Modifiers::retain(&mut state.susceptibility_modifiers, person, |modifier| {
            !modifier.infection_scoped
        });
        let modifier_bound = Modifiers::bound(&state.modifiers, person);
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

    /// `person`'s rate function, indexed by time since infection; `None` if
    /// they were never assigned one.
    fn infectiousness_rate_fn(&self, person: EntityId<Self::Entity>) -> Option<&AnyInfectionRate> {
        let state = state::<M, _>(self)?;
        Some(state.rate_fn(state.assigned.get(person)?))
    }

    /// When `person`'s current infection began; `None` if they were never infected.
    fn infection_time(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        let assigned = state::<M, _>(self)?.assigned.get(person)?;
        Some(assigned.infection_time)
    }

    /// The details of `person`'s current infection; `None` if they were
    /// never infected.
    fn infection_details(&self, person: EntityId<Self::Entity>) -> Option<&Self::Details> {
        let assigned = state::<M, _>(self)?.assigned.get(person)?;
        Some(&assigned.details)
    }

    /// How many times `person` has been infected.
    fn infection_count(&self, person: EntityId<Self::Entity>) -> usize {
        infection_index::<M, _>(self, person).map_or(0, |index| index as usize + 1)
    }

    /// The infections `person` had before their current one, oldest first.
    fn past_infections(&self, person: EntityId<Self::Entity>) -> &[PastInfection<Self::Details>] {
        state::<M, _>(self)
            .and_then(|state| state.past.get(&person))
            .map_or(&[], Vec::as_slice)
    }

    /// Time since `person`'s rate function was assigned; `None` if it never was.
    fn time_since_infection(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.get_current_time() - self.infection_time(person)?)
    }

    /// When `person`'s current rate function runs out; `None` if they were
    /// never infected.
    fn infectiousness_end_time(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.infection_time(person)? + self.infectiousness_rate_fn(person)?.duration())
    }

    /// How long `person`'s current infection is infectious for; `None` if
    /// they were never infected.
    fn infectiousness_duration(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        Some(self.infectiousness_rate_fn(person)?.duration())
    }

    /// Whether `person` has a rate function that has not yet run out.
    fn is_infectious(&self, person: EntityId<Self::Entity>) -> bool {
        self.infectiousness_end_time(person)
            .is_some_and(|end| self.get_current_time() < end)
    }

    /// Upper bound on `person`'s intrinsic infectiousness, indexed by time
    /// from now: their rate function, scaled up by modifiers above one.
    ///
    /// # Panics
    ///
    /// If `person` was never infected.
    fn majorizing_infectiousness_rate_fn(
        &self,
        person: EntityId<Self::Entity>,
    ) -> TransformedInvertibleRateFn<'_, AnyInfectionRate> {
        // One record lookup: this runs once per proposal.
        let state = state::<M, _>(self).expect("person was never infected");
        let assigned = state
            .assigned
            .get(person)
            .expect("person was never infected");
        TransformedInvertibleRateFn::new(
            state.rate_fn(assigned),
            assigned.modifier_bound * state.group_bound,
            self.get_current_time() - assigned.infection_time,
        )
    }

    /// Current infectiousness before any contact structure: the rate
    /// function now times [`Self::infectiousness_multiplier`]. `None` if never
    /// infected; 0 once the rate function has run out.
    fn intrinsic_infectiousness(&self, person: EntityId<Self::Entity>) -> Option<f64> {
        let state = state::<M, _>(self)?;
        let assigned = state.assigned.get(person)?;
        let rate = state
            .rate_fn(assigned)
            .rate(self.get_current_time() - assigned.infection_time);
        Some(self.infectiousness_multiplier(person) * rate)
    }

    /// Combine active infectiousness modifiers into one factor. The default
    /// multiplies them ([`ActiveModifiers::product`]); override for additive
    /// reductions, strictest-wins (`min`), or special rules between kinds.
    ///
    /// The returned value must be finite, non-negative, and no larger than
    /// `active.product().max(1.0)` so the transmission loop's forecast bound
    /// remains valid.
    fn combine_infectiousness_modifiers(
        &self,
        _person: EntityId<Self::Entity>,
        active: &ActiveModifiers,
    ) -> f64 {
        active.product()
    }

    /// Combine active susceptibility modifiers into one factor. The default
    /// multiplies them ([`ActiveModifiers::product`]); override for additive
    /// reductions, strictest-wins (`min`), or special rules between kinds.
    fn combine_susceptibility_modifiers(
        &self,
        _person: EntityId<Self::Entity>,
        active: &ActiveModifiers,
    ) -> f64 {
        active.product()
    }

    /// Combined value of `person`'s active infectiousness modifiers, their own
    /// and those set by property values that are not limited to settings
    /// (`1.0` if none).
    fn infectiousness_multiplier(&self, person: EntityId<Self::Entity>) -> f64 {
        let Some(state) = state::<M, _>(self) else {
            return 1.0;
        };
        let mut entries = SmallVec::new();
        Modifiers::collect(
            &state.modifiers,
            person,
            self.as_ref(),
            &(),
            None,
            &mut entries,
        );
        state.group_modifiers.collect(
            self.as_ref(),
            person,
            Side::Infectiousness,
            None,
            None,
            &mut entries,
        );
        combine_side(self, person, Side::Infectiousness, &entries)
    }

    /// Set what `modifier` does to `target`: one person, or everyone whose
    /// properties equal a query (`with!(Person, WearsMask(true))`, or
    /// `with!(Person)` for everyone), read from their values at every
    /// attempt. Setting it again for the same person, or the same values and
    /// region, replaces it, and a [`TransmissionModifier`] with no factors
    /// clears it. A person's modifier, and query entries of one kind keyed
    /// by different property lists, all combine.
    ///
    /// A [`clock_time`](TransmissionModifier::clock_time) window on one
    /// person starts and ends with passive plans, which do not keep the
    /// simulation running on their own; where two windows of one kind
    /// overlap, the later call takes precedence and the earlier one does not
    /// resume after it.
    ///
    /// # Panics
    ///
    /// If `target` is a person and `effect` has
    /// [`for_residents_of`](TransmissionModifier::for_residents_of), or
    /// `target` is a query and `effect` has
    /// [`for_current_infection`](TransmissionModifier::for_current_infection).
    fn set_modifier<K: ModifierKind>(
        &mut self,
        target: impl ModifierTarget<Self::Entity>,
        modifier: K,
        effect: TransmissionModifier<Self::Entity, Self::Details>,
    ) where
        Context: InfectionManager<M, Details = Self::Details>,
    {
        target.set_modifier::<M, Self, K>(self, modifier, effect);
    }

    /// Clear every entry of `modifier` set on a query, across all property
    /// lists and regions. Modifiers of the same kind set on one person are
    /// not affected.
    fn clear_modifier<K: ModifierKind>(&mut self, modifier: K) {
        state_mut::<M, _>(self)
            .group_modifiers
            .clear_kind(modifier.key());
        refresh_group_bound::<M, _>(self);
    }

    /// Combined value of the infectiousness factors on `person`, their own
    /// and those set on a query, that are read per attempt and cover one in
    /// their group of `setting` (`1.0` if none).
    /// Nothing else applies them: a model that sets modifiers with
    /// [`in_settings`](TransmissionModifier::in_settings) or
    /// [`in_regions`](TransmissionModifier::in_regions) multiplies this
    /// into the total it gives
    /// [`accept_proposal`](crate::core_epi::TransmissionManager::accept_proposal).
    fn setting_infectiousness_modifier<S: SettingKind<Entity = Self::Entity>>(
        &self,
        person: EntityId<Self::Entity>,
        setting: S,
    ) -> f64 {
        attempt_modifier::<M, _>(
            self,
            person,
            Through::Setting(TypeId::of::<S>(), setting.index()),
            |context| region_of_setting(context, person, setting),
            Side::Infectiousness,
            None,
        )
    }

    /// As [`setting_infectiousness_modifier`](Self::setting_infectiousness_modifier)
    /// for susceptibility: the model multiplies it into
    /// [`base_susceptibility`](Self::base_susceptibility) for an attempt in
    /// `setting` carrying `details`.
    fn setting_susceptibility_modifier<S: SettingKind<Entity = Self::Entity>>(
        &self,
        person: EntityId<Self::Entity>,
        setting: S,
        details: &Self::Details,
    ) -> f64 {
        attempt_modifier::<M, _>(
            self,
            person,
            Through::Setting(TypeId::of::<S>(), setting.index()),
            |context| region_of_setting(context, person, setting),
            Side::Susceptibility,
            Some(details),
        )
    }

    /// Combined value of the infectiousness factors on `person`, their own
    /// and those set on a query, that are read per attempt and cover one
    /// along an edge of `layer` (`1.0` if none).
    /// `place` is the region the edge is located in, if the model gives its
    /// edges one, e.g. in their data. Nothing else applies these factors: a
    /// network model that sets modifiers with
    /// [`in_layers`](TransmissionModifier::in_layers) or
    /// [`in_regions`](TransmissionModifier::in_regions) multiplies this into
    /// the total it gives
    /// [`accept_proposal`](crate::core_epi::TransmissionManager::accept_proposal).
    fn layer_infectiousness_modifier<N: Network<Entity = Self::Entity>>(
        &self,
        person: EntityId<Self::Entity>,
        layer: N,
        place: Option<RegionId>,
    ) -> f64 {
        attempt_modifier::<M, _>(
            self,
            person,
            Through::Layer(TypeId::of::<N>(), layer.layer()),
            |_| place,
            Side::Infectiousness,
            None,
        )
    }

    /// As [`layer_infectiousness_modifier`](Self::layer_infectiousness_modifier)
    /// for susceptibility: the model multiplies it into
    /// [`base_susceptibility`](Self::base_susceptibility) for an attempt
    /// along an edge of `layer`.
    fn layer_susceptibility_modifier<N: Network<Entity = Self::Entity>>(
        &self,
        person: EntityId<Self::Entity>,
        layer: N,
        place: Option<RegionId>,
        details: &Self::Details,
    ) -> f64 {
        attempt_modifier::<M, _>(
            self,
            person,
            Through::Layer(TypeId::of::<N>(), layer.layer()),
            |_| place,
            Side::Susceptibility,
            Some(details),
        )
    }

    /// Remove `modifier` from `person` (both infectiousness and susceptibility)
    /// and cancel any scheduled start of it that has not fired yet. Entries
    /// of the same kind set on a query are not affected.
    fn remove_modifier<K: ModifierKind>(&mut self, person: EntityId<Self::Entity>, modifier: K) {
        remove_person_modifier::<M, _>(self, person, modifier.key());
    }

    /// Probability that an attempt by `infector` carrying `details` infects
    /// `person`, before modifiers. `infector` is `None` when the model asks
    /// with no particular infector; the loop always passes one. The default
    /// is permanent immunity: `1.0` if never infected, else `0.0`.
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

    /// Probability that an attempt by `infector` carrying `details` infects
    /// `person`: [`base_susceptibility`](Self::base_susceptibility) times
    /// [`susceptibility_multiplier`](Self::susceptibility_multiplier). The
    /// transmission loop panics if it is outside `[0, 1]`.
    fn susceptibility(
        &self,
        person: EntityId<Self::Entity>,
        infector: Option<EntityId<Self::Entity>>,
        details: &Self::Details,
    ) -> f64 {
        self.base_susceptibility(person, infector, details)
            * self.susceptibility_multiplier(person, details)
    }

    /// Combined value of `person`'s active susceptibility modifiers, their own
    /// and those set by property values that are not limited to settings,
    /// against an attempt carrying `details` (`1.0` if none).
    fn susceptibility_multiplier(
        &self,
        person: EntityId<Self::Entity>,
        details: &Self::Details,
    ) -> f64 {
        let Some(state) = state::<M, _>(self) else {
            return 1.0;
        };
        let mut entries = SmallVec::new();
        Modifiers::collect(
            &state.susceptibility_modifiers,
            person,
            self.as_ref(),
            details,
            None,
            &mut entries,
        );
        state.group_modifiers.collect(
            self.as_ref(),
            person,
            Side::Susceptibility,
            None,
            Some(details),
            &mut entries,
        );
        combine_side(self, person, Side::Susceptibility, &entries)
    }

    /// Called when `infectee` is infected, after their rate function is
    /// assigned. A seed has no `infector`.
    fn on_infected(
        &mut self,
        _infector: Option<EntityId<Self::Entity>>,
        _infectee: EntityId<Self::Entity>,
        _details: Self::Details,
    ) {
    }
}
