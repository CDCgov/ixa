// ANCHOR: imports
use ixa::core_epi::prelude::*;
use ixa::prelude::*;
use ixa::trace;
use rand_distr::Exp;

use crate::parameters::{Parameters, ParametersExt};
use crate::people::{InfectionStatus, Person, PersonId};
// ANCHOR_END: imports

// ANCHOR: define_rng
define_rng!(InfectiousPeriodRng);
// ANCHOR_END: define_rng

// ANCHOR: marker
/// Names our pathogen for `core_epi`.
pub struct Pathogen;
// ANCHOR_END: marker

// ANCHOR: infection_manager
impl InfectionManager<Pathogen> for Context {
    type Entity = Person;
    type Details = ();

    // ANCHOR: draw_infectiousness_rate_fn
    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        let &Parameters {
            infectiousness,
            infectious_period,
            ..
        } = self.get_parameters();
        let duration =
            self.sample_distr(InfectiousPeriodRng, Exp::new(1.0 / infectious_period).unwrap());
        ConstantRateFn::new(infectiousness, duration).into()
    }
    // ANCHOR_END: draw_infectiousness_rate_fn

    // ANCHOR: on_infected
    fn on_infected(&mut self, _infector: Option<PersonId>, infectee: PersonId, _details: ()) {
        trace!("{:?} was infected", infectee);
        self.set_property(infectee, InfectionStatus::I);

        let recovery_time = self.infectiousness_end_time(infectee).unwrap();
        self.add_plan(recovery_time, move |context| {
            context.set_property(infectee, InfectionStatus::R);
        });
    }
    // ANCHOR_END: on_infected
}
// ANCHOR_END: infection_manager

// ANCHOR: transmission_manager
impl TransmissionManager<Pathogen> for Context {}
// ANCHOR_END: transmission_manager

// ANCHOR: init
pub fn init(context: &mut Context) {
    trace!("Initializing infection");
    context.setup_transmission_loop();
    let initial_infections = context.get_parameters().initial_infections;
    context.seed_infections(Person, initial_infections);
}
// ANCHOR_END: init
