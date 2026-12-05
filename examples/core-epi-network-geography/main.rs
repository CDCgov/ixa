//! Interventions by geography on a contact network: the line list of the
//! `core-epi-settings` example as a network with a layer of household, school
//! and workplace ties, each tie located in the county of its household,
//! school or workplace. Every tie transmits at the same rate.
//!
//! Two mask rules show the two ways a modifier meets a region: at work in the
//! workplaces located in two counties, and at school for the residents of
//! the third. It runs the outbreak with and without them and prints the
//! cases by home county.
use ixa::core_epi::prelude::*;
use ixa::prelude::*;
use ixa::HashMap;
use rand_distr::Exp;

define_entity!(Person);
define_regions!(Region {
    State = "state",
    County = "county",
});
// An edge's data is the county the tie is located in.
define_network!(
    Contact,
    Person,
    layers = { Household, School, Workplace },
    data = RegionId
);
define_modifier!(WorkMasks);
define_modifier!(SchoolMasks);
define_property!(struct WearsMask(bool), Person, default_const = WearsMask(false));
define_rng!(InfectiousPeriodRng);
define_rng!(ContactRng);
define_rng!(ComplianceRng);

const SEED: u64 = 42;
const POPULATION_FILE: &str = "examples/core-epi-settings/input/people.csv";
const HOUSEHOLDS_PER_COUNTY: usize = 141;
const INITIAL_INFECTIONS: usize = 5;
/// Infection attempts per day along each tie.
const RATE_PER_TIE: f64 = 0.04;
const INFECTIOUS_PERIOD: f64 = 5.0;
const MASK_ACCEPTANCE: f64 = 0.7;

/// Marker type the `core_epi` traits are implemented for.
struct Outbreak;

/// The layer and county of the tie an infection passed along.
type Tie = (Contact, RegionId);

#[derive(Default)]
struct CasesByCounty(Vec<usize>);
define_data_plugin!(CasesPlugin, CasesByCounty, CasesByCounty::default());

/// Number of ties `person` has, over every layer.
fn tie_count(context: &Context, person: PersonId) -> usize {
    let mut count = 0;
    for &layer in Contact::ALL {
        count += context.get_degree(layer, person);
    }
    count
}

impl InfectionManager<Outbreak> for Context {
    type Entity = Person;
    // `None` for a seed.
    type Details = Option<Tie>;

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        let duration = self.sample_distr(
            InfectiousPeriodRng,
            Exp::new(1.0 / INFECTIOUS_PERIOD).unwrap(),
        );
        ConstantRateFn::new(RATE_PER_TIE, duration).into()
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
        // Modifiers limited to layers or to places, on the contact's side.
        match details {
            Some((layer, county)) => {
                self.layer_susceptibility_modifier(person, *layer, Some(*county), details)
            }
            None => 1.0,
        }
    }

    fn on_infected(
        &mut self,
        _infector: Option<PersonId>,
        infectee: PersonId,
        _details: Self::Details,
    ) {
        let county = self.region_of(infectee, Region::County).unwrap();
        let position = self.region_position(county);
        self.get_data_mut(CasesPlugin).0[position] += 1;
    }
}

impl TransmissionManager<Outbreak> for Context {
    // The network does not change, so the forecast is exact.
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        tie_count(self, person) as f64
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<(PersonId, Option<Tie>)> {
        // One of the person's ties, uniformly over every layer.
        let ties = tie_count(self, person);
        if ties == 0 {
            return None;
        }
        let mut index = self.sample_range(ContactRng, 0..ties);
        let mut drawn = None;
        for &layer in Contact::ALL {
            let edges = self.get_edges(layer, person);
            if index < edges.len() {
                drawn = Some((layer, &edges[index]));
                break;
            }
            index -= edges.len();
        }
        let (layer, edge) = drawn?;
        let county = edge.data;

        // Modifiers limited to layers or to places, on the infector's side.
        // The others are already in `intrinsic_infectiousness`.
        let total = self.intrinsic_infectiousness(person)?
            * ties as f64
            * self.layer_infectiousness_modifier(person, layer, Some(county));
        if !self.accept_proposal(person, total, forecast) {
            return None;
        }
        Some((edge.neighbor, Some((layer, county))))
    }
}

/// The number in an id like `H0042` or `S09`.
fn id_number(id: &str) -> usize {
    id[1..].parse().unwrap()
}

/// Load the line list: people in their home county, and a tie between every
/// two members of a household, school or workplace.
fn load_population(context: &mut Context) {
    let state = context.region_for_key(Region::State, None, "18");
    let counties = ["18001", "18003", "18005"]
        .map(|code| context.region_for_key(Region::County, Some(state), code));
    context.get_data_mut(CasesPlugin).0 = vec![0; counties.len()];

    // Members and county of each household, school and workplace, by id.
    let mut groups: [HashMap<String, (RegionId, Vec<PersonId>)>; 3] = Default::default();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(POPULATION_FILE);
    let mut reader = csv::Reader::from_path(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    for row in reader.records() {
        let row = row.unwrap();
        let person = context.add_entity(Person).unwrap();
        let wears_mask = context.sample_bool(ComplianceRng, MASK_ACCEPTANCE);
        context.set_property(person, WearsMask(wears_mask));

        let home_county = counties[(id_number(&row[1]) - 1) / HOUSEHOLDS_PER_COUNTY];
        context.set_region(person, home_county);
        for (layer, id) in [&row[1], &row[2], &row[3]].into_iter().enumerate() {
            if id.is_empty() {
                continue;
            }
            let county = match layer {
                0 => home_county,
                _ => counties[id_number(id) % counties.len()],
            };
            let group = groups[layer]
                .entry(id.to_string())
                .or_insert_with(|| (county, Vec::new()));
            group.1.push(person);
        }
    }

    for (layer, groups) in Contact::ALL.iter().zip(&groups) {
        let mut ties = Vec::new();
        for (county, members) in groups.values() {
            for (position, &first) in members.iter().enumerate() {
                for &second in &members[position + 1..] {
                    ties.push((first, second, *county));
                }
            }
        }
        context.add_edges_bidi(*layer, ties).unwrap();
    }
}

fn set_interventions(context: &mut Context) {
    let counties = context.regions_at(Region::County).to_vec();

    // By where the workplace is: mask wearers, on ties located in two
    // counties, from day 10 to day 60.
    context.set_modifier_for(
        with!(Person, WearsMask(true)),
        WorkMasks,
        TransmissionModifier::new()
            .infectiousness(0.4)
            .susceptibility(0.6)
            .during(10.0..60.0)
            .in_layers([Contact::Workplace])
            .in_regions([counties[0], counties[1]]),
    );

    // By where the person lives: residents of the third county, on their
    // school ties wherever the school is.
    context.set_modifier_for(
        with!(Person),
        SchoolMasks,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.7)
            .for_residents_of([counties[2]])
            .in_layers([Contact::School]),
    );
}

fn run(with_interventions: bool) -> Vec<(String, usize)> {
    let mut context = Context::new();
    context.init_random(SEED);
    load_population(&mut context);
    if with_interventions {
        set_interventions(&mut context);
    }
    context.setup_transmission_loop();
    context.seed_infections(Person, INITIAL_INFECTIONS);
    context.execute();

    let cases = &context.get_data(CasesPlugin).0;
    let mut by_county = Vec::new();
    for &county in context.regions_at(Region::County) {
        let name = context.region_name(county).to_string();
        by_county.push((name, cases[context.region_position(county)]));
    }
    by_county
}

fn main() {
    let without = run(false);
    let with = run(true);
    println!("county  intervention             cases without  cases with");
    let labels = [
        "masks in its workplaces",
        "masks in its workplaces",
        "residents mask at school",
    ];
    for (position, (county, cases_without)) in without.iter().enumerate() {
        println!(
            "{county:>6}  {:<24} {cases_without:>13}  {:>10}",
            labels[position], with[position].1
        );
    }
}
