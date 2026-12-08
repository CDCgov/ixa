//! The population and its settings, loaded from a line list: each row is one
//! person with their household, and optionally school and workplace, by id.
//! The community is the population group everyone is in.
use std::path::Path;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

use crate::parameters::ParametersExt;

define_entity!(Person);

define_settings!(pub Setting for Person {
    Household = "household",
    School = "school",
    Workplace = "workplace",
    Community = "community",
});

define_property!(struct Age(u8), Person);

/// Configure the settings, then create one person per row of the line list,
/// creating each setting group the first time its id appears.
pub fn setup(context: &mut Context) {
    let parameters = context.get_parameters().clone();
    context.set_setting_alpha(Setting::Household, parameters.household_alpha);
    context.set_setting_alpha(Setting::School, parameters.school_alpha);
    context.set_setting_alpha(Setting::Workplace, parameters.workplace_alpha);
    context.set_setting_alpha(Setting::Community, parameters.community_alpha);
    context.create_population_setting_group(Setting::Community, ());
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Household, parameters.household_ratio),
        (Setting::School, parameters.school_ratio),
        (Setting::Workplace, parameters.workplace_ratio),
        (Setting::Community, parameters.community_ratio),
    ]));

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(&parameters.population_file);
    let mut reader = csv::Reader::from_path(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let mut households: IdRegistry<Vec<u8>, SettingGroupId<Setting>> = IdRegistry::new();
    let mut schools: IdRegistry<Vec<u8>, SettingGroupId<Setting>> = IdRegistry::new();
    let mut workplaces: IdRegistry<Vec<u8>, SettingGroupId<Setting>> = IdRegistry::new();
    let mut row = csv::ByteRecord::new();
    while reader.read_byte_record(&mut row).unwrap() {
        let age: u8 = std::str::from_utf8(&row[0]).unwrap().parse().unwrap();
        let person = context.add_entity(with!(Person, Age(age))).unwrap();
        // Borrowed byte slices avoid allocating on cache hits; the maps drop at end of setup.
        let household = households.get_or_create_ref(context, &row[1], |ctx| {
            ctx.create_setting_group(Setting::Household, ())
        });
        context.add_setting_member(household, person);
        if !row[2].is_empty() {
            let school = schools.get_or_create_ref(context, &row[2], |ctx| {
                ctx.create_setting_group(Setting::School, ())
            });
            context.add_setting_member(school, person);
        }
        if !row[3].is_empty() {
            let workplace = workplaces.get_or_create_ref(context, &row[3], |ctx| {
                ctx.create_setting_group(Setting::Workplace, ())
            });
            context.add_setting_member(workplace, person);
        }
    }
}
