//! Interventions by geography on the `core_epi` transmission loop: the
//! outbreak of the `core-epi-settings` example with its households, schools
//! and workplaces placed in the three counties of a state (see
//! `population`), and mask and stay-home interventions that cover some
//! counties, some settings, or the state (see `interventions`). It runs the
//! outbreak with and without them and prints the cases by home county.
mod interventions;
mod population;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;
use rand_distr::Exp;

use crate::population::{Person, PersonId, Setting};

/// Marker type the `core_epi` traits are implemented for.
pub struct Outbreak;

define_rng!(InfectiousPeriodRng);

const SEED: u64 = 42;
const INITIAL_INFECTIONS: usize = 5;
const INTRINSIC_INFECTIOUSNESS: f64 = 0.2;
const INFECTIOUS_PERIOD: f64 = 5.0;

impl InfectionManager<Outbreak> for Context {
    type Entity = Person;
    // The setting each transmission happened in; `None` for a seed.
    type Details = Option<Setting>;

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        let duration = self.sample_distr(
            InfectiousPeriodRng,
            Exp::new(1.0 / INFECTIOUS_PERIOD).unwrap(),
        );
        ConstantRateFn::new(INTRINSIC_INFECTIOUSNESS, duration).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        _infector: Option<PersonId>,
        details: &Self::Details,
    ) -> f64 {
        if self.infection_time(person).is_some() {
            return 0.0;
        }
        // Modifiers limited to settings or to places, on the contact's side.
        match details {
            Some(setting) => self.setting_susceptibility_modifier(person, *setting, details),
            None => 1.0,
        }
    }

    fn on_infected(
        &mut self,
        _infector: Option<PersonId>,
        infectee: PersonId,
        _details: Option<Setting>,
    ) {
        interventions::record_case(self, infectee);
    }
}

impl TransmissionManager<Outbreak> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<Setting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<(PersonId, Option<Setting>)> {
        let setting = self.sample_setting::<Setting>(person)?;
        // Modifiers limited to settings or to places, on the infector's
        // side. The others are already in `intrinsic_infectiousness`.
        let total = self.intrinsic_infectiousness(person)?
            * self.setting_multiplier(person, setting)
            * self.setting_infectiousness_modifier(person, setting);
        if !self.accept_proposal(person, total, forecast) {
            return None;
        }
        let contact = self.sample_setting_contact(person, setting)?;
        Some((contact, Some(setting)))
    }
}

fn run(with_interventions: bool) -> Vec<(String, usize)> {
    let mut context = Context::new();
    context.init_random(SEED);
    population::setup(&mut context);
    if with_interventions {
        interventions::setup(&mut context);
    }
    context.setup_transmission_loop();
    context.seed_infections(Person, INITIAL_INFECTIONS);
    context.execute();
    interventions::cases_by_county(&context)
}

fn main() {
    let without = run(false);
    let with = run(true);
    println!("county  local intervention  cases without  cases with");
    let labels = ["mask mandate", "mask mandate", "masks in schools"];
    for (position, (county, cases_without)) in without.iter().enumerate() {
        println!(
            "{county:>6}  {:<18}  {cases_without:>13}  {:>10}",
            labels[position], with[position].1
        );
    }
}
