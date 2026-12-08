//! A minimal SIR outbreak on the `core_epi` transmission loop: people loaded
//! from a line list into households, schools and workplaces (see `settings`),
//! each transmission attempt finding the person in one of those or in the
//! community, a constant intrinsic infectiousness over an infectious period
//! drawn per person from an exponential distribution, and a few seeded
//! infections.
//!
//! Total infectiousness is the intrinsic infectiousness times each setting's
//! participation-symmetric multiplier `(P_g - pi_i) * P_g^(alpha - 1)`,
//! weighted by the person's itinerary. R0 is roughly
//! `intrinsic_infectiousness * infectious_period * mean multiplier`.
mod parameters;
mod settings;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;
use ixa::ExecutionPhase;
use rand_distr::Exp;

use crate::parameters::{Parameters, ParametersExt};
use crate::settings::{Person, PersonId, Setting};

/// Marker type the `core_epi` traits are implemented for.
struct CoreEpiExample;

define_rng!(InfectiousPeriodRng);
define_property!(
    enum InfectionStatus {
        Susceptible,
        Infected,
    },
    Person,
    default_const = InfectionStatus::Susceptible
);

/// Transmissions counted by the setting they happened in, by kind index.
#[derive(Default)]
struct InfectionsBySetting([usize; MAX_SETTINGS]);
define_data_plugin!(
    InfectionsBySettingPlugin,
    InfectionsBySetting,
    InfectionsBySetting::default()
);

impl InfectionManager<CoreEpiExample> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (Setting, SettingGroupId<Setting>);

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        let params = self.get_parameters();
        let duration = self.sample_distr(
            InfectiousPeriodRng,
            Exp::new(1.0 / params.infectious_period).unwrap(),
        );
        ConstantRateFn::new(params.intrinsic_infectiousness, duration).into()
    }

    fn on_infected(
        &mut self,
        _infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<(Setting, SettingGroupId<Setting>)>,
    ) {
        self.set_property(infectee, InfectionStatus::Infected);
        if let Some((setting, _group)) = place {
            self.get_data_mut(InfectionsBySettingPlugin).0[setting.index()] += 1;
        }
    }
}

impl TransmissionManager<CoreEpiExample> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<Setting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), (Setting, SettingGroupId<Setting>)>> {
        self.evaluate_setting_forecast::<Setting>(person, forecast)
    }
}

fn main() {
    let mut context = Context::new();
    context.set_parameters(Parameters::default());
    let &Parameters {
        seed,
        initial_infections,
        ..
    } = context.get_parameters();

    context.init_random(seed);
    settings::setup(&mut context);
    context.index_property::<Person, InfectionStatus>();

    context.setup_transmission_loop();
    context.seed_infections(Person, initial_infections);

    context.add_periodic_plan_with_phase(
        1.0,
        |context| {
            println!(
                "day {:>3}: {} infected",
                context.get_current_time(),
                context.query_entity_count(with!(Person, InfectionStatus::Infected))
            );
        },
        ExecutionPhase::Last,
    );
    context.execute();

    let infections = &context.get_data(InfectionsBySettingPlugin).0;
    for setting in context.setting_kinds::<Setting>() {
        println!(
            "infected at {}: {}",
            context.setting_name(setting),
            infections[setting.index()]
        );
    }
}
