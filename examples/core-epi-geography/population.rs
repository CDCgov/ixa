//! The population: the line list of the `core-epi-settings` example, placed
//! in one state with three counties. Each household is in a county and so
//! are its members; each school and workplace is in a county too and draws
//! people from all three, so people mix across county lines.
use std::path::Path;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

define_entity!(Person);

define_settings!(pub Setting for Person {
    Household = "household",
    School = "school",
    Workplace = "workplace",
    Community = "community",
});

define_regions!(pub Region {
    State = "state",
    County = "county",
});

const POPULATION_FILE: &str = "examples/core-epi-settings/input/people.csv";
const HOUSEHOLDS_PER_COUNTY: usize = 141;

/// The number in an id like `H0042` or `S09`.
fn id_number(id: &str) -> usize {
    id[1..].parse().unwrap()
}

pub fn setup(context: &mut Context) {
    context.set_setting_alpha(Setting::Household, 1.0);
    context.set_setting_alpha(Setting::School, 0.5);
    context.set_setting_alpha(Setting::Workplace, 0.5);
    context.set_setting_alpha(Setting::Community, 0.0);
    context.create_population_setting_group(Setting::Community);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Household, 0.4),
        (Setting::School, 0.3),
        (Setting::Workplace, 0.3),
        (Setting::Community, 0.3),
    ]));

    // Regions nest by key under their parent, as FIPS codes do.
    let state = context.region_for_key(Region::State, None, "18");
    let counties = ["18001", "18003", "18005"]
        .map(|code| context.region_for_key(Region::County, Some(state), code));

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(POPULATION_FILE);
    let mut reader = csv::Reader::from_path(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    for row in reader.records() {
        let row = row.unwrap();
        let person = context.add_entity(Person).unwrap();

        let home_county = counties[(id_number(&row[1]) - 1) / HOUSEHOLDS_PER_COUNTY];
        context.set_region(person, home_county);
        let household = context.setting_group_for_key(Setting::Household, &row[1]);
        context.set_setting_group_region(household, home_county);
        context.add_setting_member(household, person);

        if !row[2].is_empty() {
            let school = context.setting_group_for_key(Setting::School, &row[2]);
            context.set_setting_group_region(school, counties[id_number(&row[2]) % counties.len()]);
            context.add_setting_member(school, person);
        }
        if !row[3].is_empty() {
            let workplace = context.setting_group_for_key(Setting::Workplace, &row[3]);
            context
                .set_setting_group_region(workplace, counties[id_number(&row[3]) % counties.len()]);
            context.add_setting_member(workplace, person);
        }
    }
}
