use rand_distr::Exp;

use crate::core_epi::infection_manager::{
    advance_forecast_generation, forecast_generation, infectiousness_through,
    person_modifier_bound, proposal_state, start_transmission_loop, susceptibility_through,
    InfectionManager, InfectiousnessAssignedEvent, ModifierBoundRaisedEvent,
};
use crate::core_epi::rate::InvertibleRate;
use crate::core_epi::settings::{SettingGroupId, SettingKind, SettingsExt};
use crate::entity::query::Query;
use crate::entity::{Entity, EntityId};
use crate::prelude::*;

/// A contact attempt returned by [`TransmissionManager::sample_contact`] or
/// [`TransmissionManager::evaluate_forecast`]: who was contacted, the infection
/// details, and the optional [`Place`](InfectionManager::Place) describing how
/// or where the attempt occurred.
pub struct ContactAttempt<E: Entity, D = (), R = ()> {
    pub contact: EntityId<E>,
    pub details: D,
    pub place: Option<R>,
}

impl<E: Entity, D, R> ContactAttempt<E, D, R> {
    /// An attempt with no place.
    pub fn new(contact: EntityId<E>, details: D) -> Self {
        Self {
            contact,
            details,
            place: None,
        }
    }

    /// An attempt at `place` (for example a setting group, network layer and
    /// edge data, or a hybrid enum).
    pub fn at(contact: EntityId<E>, details: D, place: R) -> Self {
        Self {
            contact,
            details,
            place: Some(place),
        }
    }
}

impl<E: Entity, D, R> From<(EntityId<E>, D)> for ContactAttempt<E, D, R> {
    fn from((contact, details): (EntityId<E>, D)) -> Self {
        Self::new(contact, details)
    }
}

define_rng!(CoreEpiTransmissionRng);
define_rng!(CoreEpiInfectionRng);

const BOUND_TOLERANCE: f64 = 1e-9;
const BOUND_SLACK: f64 = 1e-12;

fn sample_if_uncertain<C: crate::ContextRandomExt>(context: &C, probability: f64) -> bool {
    probability >= 1.0
        || (probability > 0.0 && context.sample_bool(CoreEpiTransmissionRng, probability))
}

/// The transmission loop: proposals drawn from
/// [`forecast_total_infectiousness`](Self::forecast_total_infectiousness) are
/// thinned to attempts by [`evaluate_forecast`](Self::evaluate_forecast),
/// modifiers and policies are applied by the loop using the attempt's
/// [`Place`](InfectionManager::Place), and accepted attempts
/// transmit according to the contact's susceptibility.
pub trait TransmissionManager<M: 'static>:
    InfectionManager<M> + crate::ContextRandomExt + ContextEntitiesExt
where
    Context: TransmissionManager<M>
        + InfectionManager<
            M,
            Entity = <Self as InfectionManager<M>>::Entity,
            Details = <Self as InfectionManager<M>>::Details,
            Place = <Self as InfectionManager<M>>::Place,
        >,
{
    /// Factor on `person`'s infectiousness rate from their contacts now; 1 by
    /// default. Read only by the default [`evaluate_forecast`](Self::evaluate_forecast).
    fn contact_multiplier(&self, _person: EntityId<Self::Entity>) -> f64 {
        1.0
    }

    /// Upper bound on [`contact_multiplier`](Self::contact_multiplier) until
    /// `person`'s next proposal; by default the multiplier now.
    fn max_contact_multiplier(&self, person: EntityId<Self::Entity>) -> f64 {
        self.contact_multiplier(person)
    }

    /// Who `person` contacts in an attempt, the infection details, and the
    /// optional contact context. Defaults to uniform mixing across the
    /// population with [`details_from`](Self::details_from) and no contact
    /// context.
    fn sample_contact(
        &self,
        person: EntityId<Self::Entity>,
    ) -> Option<ContactAttempt<Self::Entity, Self::Details, Self::Place>> {
        let contact = self.sample_anyone_else(person)?;
        Some(ContactAttempt::new(contact, self.details_from(person)))
    }

    /// The details of an infection `infector` passes on; defaults to
    /// `Self::Details::default()`.
    fn details_from(&self, _infector: EntityId<Self::Entity>) -> Self::Details {
        Self::Details::default()
    }

    /// Someone other than `person`, uniformly from the population.
    fn sample_anyone_else(&self, person: EntityId<Self::Entity>) -> Option<EntityId<Self::Entity>> {
        self.sample(CoreEpiTransmissionRng, |rng| {
            self.query(Self::Entity::default())
                .sample_entity_excluding(rng, person)
        })
    }

    /// Upper bound on `person`'s total infectiousness before modifiers,
    /// indexed by time from now. The loop automatically scales proposals by
    /// `person`'s modifier and policy bound.
    fn forecast_total_infectiousness(&self, person: EntityId<Self::Entity>) -> impl InvertibleRate {
        let max_multiplier = self.max_contact_multiplier(person);
        assert!(
            max_multiplier.is_finite() && max_multiplier >= 0.0,
            "max_contact_multiplier of {person:?} must be finite and non-negative, \
             got {max_multiplier}"
        );
        self.majorizing_infectiousness_rate_fn(person)
            .scaled(max_multiplier)
    }

    /// Evaluate a proposal for `person` forecast at `forecast`: compute their
    /// base rate times contact multiplier, thin with
    /// [`accept_proposal`](Self::accept_proposal), and return the contact
    /// attempt. Modifiers and policies are applied by the loop afterward.
    fn evaluate_forecast(
        &self,
        person: EntityId<Self::Entity>,
        forecast: f64,
    ) -> Option<ContactAttempt<Self::Entity, Self::Details, Self::Place>> {
        let total = self.infectiousness_rate(person)? * self.contact_multiplier(person);
        if !self.accept_proposal(person, total, forecast) {
            return None;
        }
        self.sample_contact(person)
    }

    /// Standard [`sample_contact`](Self::sample_contact) for a fixed-settings
    /// model: draws a setting weighted by itinerary ratio times group
    /// multiplier, draws a contact in that group, and attaches
    /// `(setting, group).into()` as the [`Place`](InfectionManager::Place).
    fn sample_setting_attempt<S>(
        &self,
        person: EntityId<Self::Entity>,
    ) -> Option<ContactAttempt<Self::Entity, Self::Details, Self::Place>>
    where
        Self: SettingsExt,
        S: SettingKind<Entity = Self::Entity>,
        Self::Place: From<(S, SettingGroupId<S>)>,
    {
        let (setting, group) = super::settings::sample_setting_by_rate::<S, _>(self, person)?;
        let contact = self.sample_setting_contact(person, group)?;
        Some(ContactAttempt::at(
            contact,
            self.details_from(person),
            (setting, group).into(),
        ))
    }

    /// Standard [`evaluate_forecast`](Self::evaluate_forecast) for a changing
    /// settings model: draws a setting by itinerary ratio, thins by the
    /// group's multiplier, draws a contact in that group, and attaches
    /// `(setting, group).into()` as the [`Place`](InfectionManager::Place).
    fn evaluate_setting_forecast<S>(
        &self,
        person: EntityId<Self::Entity>,
        forecast: f64,
    ) -> Option<ContactAttempt<Self::Entity, Self::Details, Self::Place>>
    where
        Self: SettingsExt,
        S: SettingKind<Entity = Self::Entity>,
        Self::Place: From<(S, SettingGroupId<S>)>,
    {
        let (setting, group, multiplier) =
            super::settings::sample_setting_and_multiplier::<S, _>(self, person)?;
        let total = self.infectiousness_rate(person)? * multiplier;
        if !self.accept_proposal(person, total, forecast) {
            return None;
        }
        let contact = self.sample_setting_contact(person, group)?;
        Some(ContactAttempt::at(
            contact,
            self.details_from(person),
            (setting, group).into(),
        ))
    }

    /// Whether a proposal at `forecast` becomes an attempt at `total`
    /// infectiousness: with probability `total / forecast`.
    fn accept_proposal(&self, person: EntityId<Self::Entity>, total: f64, forecast: f64) -> bool {
        assert!(
            forecast.is_finite() && forecast > 0.0,
            "forecast {forecast} of {person:?} must be finite and positive"
        );
        assert!(
            total >= 0.0,
            "total infectiousness {total} of {person:?} must be non-negative"
        );
        assert!(
            total <= forecast * (1.0 + BOUND_TOLERANCE) + BOUND_SLACK,
            "total infectiousness {total} of {person:?} exceeds its forecast {forecast}: \
             the forecast must bound the total until the next proposal"
        );
        sample_if_uncertain(self, total / forecast)
    }

    /// Infect `infectee`: assign their rate function, then call
    /// [`on_infected`](InfectionManager::on_infected).
    fn transmit(
        &mut self,
        infector: Option<EntityId<Self::Entity>>,
        infectee: EntityId<Self::Entity>,
        details: Self::Details,
        place: Option<Self::Place>,
    ) {
        self.assign_infectiousness_rate_fn(infectee, details.clone());
        self.on_infected(infector, infectee, details, place);
    }

    /// Infect `person` with no infector, default details, and no contact context.
    fn seed_infection(&mut self, person: EntityId<Self::Entity>) {
        self.transmit(None, person, Self::Details::default(), None);
    }

    /// Infect up to `n` people sampled uniformly from those matching `query`.
    fn seed_infections<Q: Query<Self::Entity>>(&mut self, query: Q, n: usize) {
        for person in self.sample_entities(CoreEpiInfectionRng, query, n) {
            self.seed_infection(person);
        }
    }

    /// As [`seed_infections`](Self::seed_infections) with the given details.
    fn seed_infections_with<Q: Query<Self::Entity>>(
        &mut self,
        query: Q,
        n: usize,
        details: Self::Details,
    ) {
        for person in self.sample_entities(CoreEpiInfectionRng, query, n) {
            self.transmit(None, person, details.clone(), None);
        }
    }

    /// Start each person's transmission loop when assigned a rate function,
    /// and now for anyone already infected.
    fn setup_transmission_loop(&mut self) {
        let Some(already_infected) = start_transmission_loop::<M, _>(self) else {
            return;
        };
        self.subscribe_to_event(|context, event: InfectiousnessAssignedEvent<M>| {
            TransmissionManager::<M>::reforecast_transmission(context, event.person);
        });
        self.subscribe_to_event(
            |context, event: ModifierBoundRaisedEvent<M, <Self as InfectionManager<M>>::Entity>| {
                TransmissionManager::<M>::reforecast_transmission(context, event.person);
            },
        );
        for person in already_infected {
            self.reforecast_transmission(person);
        }
    }

    /// Drop `person`'s pending proposal and forecast again from now.
    fn reforecast_transmission(&mut self, person: EntityId<Self::Entity>) {
        if let Some(generation) = advance_forecast_generation::<M, _>(self, person) {
            schedule_proposal::<M, Self>(self, person, generation);
        }
    }
}

fn schedule_proposal<M, C>(
    context: &mut C,
    infector: EntityId<<C as InfectionManager<M>>::Entity>,
    generation: u32,
) where
    M: 'static,
    C: TransmissionManager<M>,
    Context: TransmissionManager<M>
        + InfectionManager<
            M,
            Entity = <C as InfectionManager<M>>::Entity,
            Details = <C as InfectionManager<M>>::Details,
            Place = <C as InfectionManager<M>>::Place,
        >,
{
    let exp_draw = context.sample_distr(CoreEpiTransmissionRng, Exp::new(1.0).unwrap());
    let now = context.get_current_time();
    let bound = person_modifier_bound::<M, _>(context, infector);
    let proposal = {
        let forecast_fn = context.forecast_total_infectiousness(infector);
        let scaled_draw = if bound == 1.0 {
            exp_draw
        } else {
            exp_draw / bound
        };
        forecast_fn.inverse_cum_rate(scaled_draw).map(|delay| {
            let proposal_time = now + delay;
            let d = proposal_time - now;
            let d_prev = (proposal_time.next_down() - now).max(0.0);
            let d_next = proposal_time.next_up() - now;
            let model_forecast = forecast_fn
                .rate(d)
                .max(forecast_fn.rate(d_prev))
                .max(forecast_fn.rate(d_next));
            (proposal_time, model_forecast)
        })
    };

    if let Some((proposal_time, model_forecast)) = proposal {
        context.add_plan(proposal_time, move |ctx| {
            handle_proposal::<M>(ctx, infector, model_forecast, bound, generation);
        });
    }
}

fn handle_proposal<M>(
    context: &mut Context,
    infector: EntityId<<Context as InfectionManager<M>>::Entity>,
    model_forecast: f64,
    scheduled_bound: f64,
    generation: u32,
) where
    M: 'static,
    Context: TransmissionManager<M>,
{
    let Some(state) = proposal_state::<M, _>(context, infector) else {
        return;
    };
    if state.generation != generation {
        return;
    }
    let attempt = if model_forecast > 0.0 {
        context.evaluate_forecast(infector, model_forecast)
    } else {
        None
    };
    if let Some(attempt) = attempt {
        let accepted = if state.has_infectiousness_modifiers {
            let infectiousness =
                infectiousness_through::<M, _>(context, infector, attempt.place.as_ref());
            assert!(
                infectiousness <= scheduled_bound * (1.0 + BOUND_TOLERANCE),
                "infectiousness modifiers of {infector:?} combine to {infectiousness}, above \
                 their bound {scheduled_bound}: a combiner must not exceed the product of the \
                 factors above 1"
            );
            sample_if_uncertain(context, infectiousness / scheduled_bound)
        } else if scheduled_bound > 1.0 {
            sample_if_uncertain(context, 1.0 / scheduled_bound)
        } else {
            true
        };
        if accepted {
            let susceptibility = if state.has_any_susceptibility_modifiers {
                susceptibility_through::<M, _>(
                    context,
                    attempt.contact,
                    Some(infector),
                    &attempt.details,
                    attempt.place.as_ref(),
                )
            } else {
                context.base_susceptibility(attempt.contact, Some(infector), &attempt.details)
            };
            assert!(
                (0.0..=1.0 + BOUND_TOLERANCE).contains(&susceptibility),
                "susceptibility {susceptibility} of {:?} is not in [0, 1]: scale \
                 susceptibilities so the largest is 1 and put the scale in the infectiousness rate",
                attempt.contact
            );
            if sample_if_uncertain(context, susceptibility) {
                context.transmit(
                    Some(infector),
                    attempt.contact,
                    attempt.details,
                    attempt.place,
                );
                if forecast_generation::<M, _>(context, infector) != Some(generation) {
                    return;
                }
            }
        }
    }
    schedule_proposal::<M, Context>(context, infector, generation);
}
