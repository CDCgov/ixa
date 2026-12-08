//! An SIR epidemic on a random contact network. People are connected according
//! to an Erdos-Renyi G(n, p) graph, and infection spreads along its edges.
use ixa::core_epi::prelude::*;
use ixa::network::generators::erdos_renyi_gnp;
use ixa::prelude::*;

// Put parameters here as constants, so the example is a self-contained file
const POPULATION: usize = 100;
const N_INITIAL_INFECTIONS: usize = 5;
const INFECTIOUSNESS: f64 = 1.0;
const INFECTIOUS_PERIOD: f64 = 1.0;
const SEED: u64 = 42;
// Probability that any two people are connected
const EDGE_PROBABILITY: f64 = 0.02;

define_entity!(Person);
define_network!(Contact, Person);
define_rng!(NetworkRng);

// For reporting, keep track of whether a person was (ever) infected
define_property!(
    struct Infected(bool),
    Person,
    default_const = Infected(false)
);

// Use the core_epi Infection and Transmission Managers
struct Pathogen;
impl InfectionManager<Pathogen> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    // Give everyone the exact same infectiousness and infectious period
    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: EntityId<Self::Entity>,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(INFECTIOUSNESS, INFECTIOUS_PERIOD).into()
    }

    // Infected(...) is only for reporting; it does not affect dynamics
    fn on_infected(
        &mut self,
        _infector: Option<EntityId<Self::Entity>>,
        infectee: EntityId<Self::Entity>,
        _details: Self::Details,
        _place: Option<Self::Place>,
    ) {
        self.set_property(infectee, Infected(true))
    }
}

impl TransmissionManager<Pathogen> for Context {
    // Total infectiousness scales with number of neighbors
    fn contact_multiplier(&self, person: EntityId<Self::Entity>) -> f64 {
        self.get_degree(Contact, person) as f64
    }

    // Identical contact rates with all neighbors
    fn sample_contact(
        &self,
        person: EntityId<Self::Entity>,
    ) -> Option<ContactAttempt<Self::Entity, Self::Details, Self::Place>> {
        self.sample_edge(NetworkRng, Contact, person)
            .map(|edge| ContactAttempt::new(edge.neighbor, ()))
    }
}

fn main() {
    let mut context = Context::new();
    context.init_random(SEED);

    // instantiate the population, keeping a vector of all person IDs
    let people: Vec<PersonId> = (0..POPULATION)
        .map(|_| context.add_entity(with!(Person)).unwrap())
        .collect();

    // generate the graph
    let graph = context
        .sample(NetworkRng, |rng| {
            erdos_renyi_gnp(POPULATION, EDGE_PROBABILITY, rng)
        })
        .unwrap();

    // load the graph as a network over all the people in the simulation
    context
        .add_simple_graph(Contact, &graph, &people, ())
        .unwrap();

    // do a quick check that we got (about) the right number of edges
    let mean_degree = 2.0 * graph.edges().len() as f64 / POPULATION as f64;
    let expected_degree = (POPULATION - 1) as f64 * EDGE_PROBABILITY;
    println!("Mean degree {mean_degree:.2} (expected {expected_degree:.2})");

    // set up and run the simulation
    context.setup_transmission_loop();
    context.seed_infections(Person, N_INITIAL_INFECTIONS);
    context.execute();

    // report the number infected
    let n_infected = context.query_entity_count(with!(Person, Infected(true)));
    println!("{n_infected} of {POPULATION} people were infected");
}
