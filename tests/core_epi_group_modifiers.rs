#![cfg(feature = "core_epi")]

use std::cell::RefCell;
use std::rc::Rc;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

define_entity!(Person);
define_property!(struct County(u8), Person, default_const = County(0));
define_property!(struct WearsMask(bool), Person, default_const = WearsMask(false));
define_settings!(Setting for Person { Home, School, Work });
define_settings!(OtherSetting for Person { Club });
define_modifier!(Mandate);
define_modifier!(Advisory);
define_regions!(Region { State = "state", County });
define_regions!(OtherRegion { Nation });
define_network!(Contact, Person, layers = { Family, Coworker }, data = Option<RegionId>);
define_network!(Partner, Person);

struct Flu;

impl InfectionManager<Flu> for Context {
    type Entity = Person;
    type Details = ();

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(1.0, 10.0).into()
    }
}

impl TransmissionManager<Flu> for Context {}

/// One masked and one unmasked person in county 1 and an unmasked person in
/// county 2.
fn three_people() -> (Context, [PersonId; 3]) {
    let mut context = Context::new();
    context.init_random(1);
    let masked = context
        .add_entity(with!(Person, County(1), WearsMask(true)))
        .unwrap();
    let unmasked = context.add_entity(with!(Person, County(1))).unwrap();
    let elsewhere = context.add_entity(with!(Person, County(2))).unwrap();
    (context, [masked, unmasked, elsewhere])
}

#[test]
fn a_modifier_covers_the_people_whose_properties_match_now() {
    let (mut context, [masked, unmasked, elsewhere]) = three_people();
    context.set_modifier(
        with!(Person, County(1), WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.25),
    );
    assert_eq!(context.infectiousness_multiplier(masked), 0.5);
    assert_eq!(context.susceptibility_multiplier(masked, &()), 0.25);
    assert_eq!(context.infectiousness_multiplier(unmasked), 1.0);
    assert_eq!(context.infectiousness_multiplier(elsewhere), 1.0);

    context.set_property(unmasked, WearsMask(true));
    assert_eq!(context.infectiousness_multiplier(unmasked), 0.5);
    context.set_property(masked, County(2));
    assert_eq!(context.infectiousness_multiplier(masked), 1.0);
}

#[test]
fn kinds_and_property_lists_multiply_and_the_same_values_replace() {
    let (mut context, [masked, unmasked, elsewhere]) = three_people();
    let half = || TransmissionModifier::new().infectiousness(0.5);
    context.set_modifier(with!(Person, County(1), WearsMask(true)), Mandate, half());
    context.set_modifier(with!(Person, County(1)), Mandate, half());
    context.set_modifier(with!(Person, County(1)), Advisory, half());
    context.set_modifier(with!(Person), Advisory, half());
    assert_eq!(context.infectiousness_multiplier(masked), 0.0625);
    assert_eq!(context.infectiousness_multiplier(unmasked), 0.125);
    assert_eq!(context.infectiousness_multiplier(elsewhere), 0.5);

    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new().infectiousness(0.1),
    );
    assert_eq!(context.infectiousness_multiplier(unmasked), 0.1 * 0.5 * 0.5);
}

#[test]
fn a_neutral_modifier_clears_the_entry() {
    let (mut context, [masked, _, elsewhere]) = three_people();
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new().susceptibility(0.5),
    );
    context.set_modifier(
        with!(Person, County(2)),
        Mandate,
        TransmissionModifier::new().susceptibility(0.2),
    );
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new(),
    );
    assert_eq!(context.susceptibility_multiplier(masked, &()), 1.0);
    assert_eq!(context.susceptibility_multiplier(elsewhere, &()), 0.2);
    // Clearing one that was never set is fine.
    context.set_modifier(
        with!(Person, County(9)),
        Advisory,
        TransmissionModifier::new(),
    );
}

#[test]
fn a_modifier_limited_to_settings_is_read_only_for_those_settings() {
    let (mut context, [masked, unmasked, _]) = three_people();
    context.set_modifier(
        with!(Person, County(1), WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.25)
            .in_settings([Setting::School, Setting::Work]),
    );
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new().infectiousness(0.5),
    );
    // Only the one not limited to settings is in the general multiplier.
    assert_eq!(context.infectiousness_multiplier(masked), 0.5);
    assert_eq!(context.susceptibility_multiplier(masked, &()), 1.0);
    assert_eq!(
        context.setting_infectiousness_modifier(masked, Setting::School),
        0.5
    );
    assert_eq!(
        context.setting_susceptibility_modifier(masked, Setting::Work, &()),
        0.25
    );
    assert_eq!(
        context.setting_infectiousness_modifier(masked, Setting::Home),
        1.0
    );
    assert_eq!(
        context.setting_susceptibility_modifier(masked, Setting::Home, &()),
        1.0
    );
    assert_eq!(
        context.setting_infectiousness_modifier(unmasked, Setting::School),
        1.0
    );
}

#[test]
fn a_step_function_set_at_the_start_follows_simulation_time() {
    let (mut context, [masked, _, _]) = three_people();
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(StepFn::new(1.0).step_at(10.0, 0.5).step_at(20.0, 1.0)),
    );
    let seen = Rc::new(RefCell::new(Vec::new()));
    for time in [5.0, 10.0, 15.0, 20.0] {
        let seen = Rc::clone(&seen);
        context.add_plan(time, move |context| {
            seen.borrow_mut()
                .push(context.infectiousness_multiplier(masked));
        });
    }
    context.execute();
    assert_eq!(*seen.borrow(), [1.0, 0.5, 0.5, 1.0]);
}

/// The rate `person` is forecast at.
fn forecast_rate(context: &Context, person: PersonId) -> f64 {
    context.majorizing_infectiousness_rate_fn(person).rate(0.0)
}

#[test]
fn a_factor_above_one_raises_the_forecast_until_it_is_cleared() {
    let (mut context, [masked, _, elsewhere]) = three_people();
    context.seed_infection(masked);
    assert_eq!(forecast_rate(&context, masked), 1.0);
    // A reduction leaves the forecast alone.
    context.set_modifier(
        with!(Person, County(2)),
        Mandate,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(forecast_rate(&context, masked), 1.0);
    // The largest value of a step function bounds it throughout, for
    // everyone: who is covered can change without a reforecast.
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new().infectiousness(StepFn::new(1.0).step_at(5.0, 3.0)),
    );
    assert_eq!(forecast_rate(&context, masked), 3.0);
    context.seed_infection(elsewhere);
    assert_eq!(forecast_rate(&context, elsewhere), 3.0);
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new(),
    );
    assert_eq!(forecast_rate(&context, masked), 1.0);
}

#[test]
fn an_outbreak_with_a_factor_above_one_stays_within_its_forecast() {
    let mut context = Context::new();
    context.init_random(3);
    for index in 0..300u32 {
        let county = (index % 3) as u8;
        context.add_entity(with!(Person, County(county))).unwrap();
    }
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new()
            .infectiousness(StepFn::new(0.2).step_at(2.0, 2.5).step_at(6.0, 0.5)),
    );
    context.setup_transmission_loop();
    context.seed_infections(Person, 3);
    // The loop panics if an attempt's rate is above what it was forecast at.
    context.execute();
}

#[test]
#[should_panic(expected = "must stay at or below 1")]
fn a_setting_modifier_above_one_panics() {
    let (mut context, _) = three_people();
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(1.5)
            .in_settings([Setting::School]),
    );
}

#[test]
#[should_panic(expected = "must be finite and non-negative")]
fn a_negative_factor_panics() {
    let _ =
        TransmissionModifier::<Person>::new().susceptibility(StepFn::new(1.0).step_at(1.0, -0.5));
}

/// A state holding two counties, and a county in another state.
fn regions(context: &mut Context) -> (RegionId, [RegionId; 3]) {
    let state = context.region_for_key(Region::State, None, "18");
    let first = context.region_for_key(Region::County, Some(state), "18001");
    let second = context.region_for_key(Region::County, Some(state), "18003");
    let other_state = context.region_for_key(Region::State, None, "17");
    let outside = context.region_for_key(Region::County, Some(other_state), "17001");
    (state, [first, second, outside])
}

#[test]
fn regions_nest_by_key_under_their_parent() {
    let mut context = Context::new();
    let (state, [first, second, outside]) = regions(&mut context);
    assert_eq!(
        context.region_for_key(Region::County, Some(state), "18001"),
        first
    );
    assert_eq!(context.region_by_key(Some(state), "18003"), Some(second));
    // The same key under another parent is another region.
    assert_eq!(context.region_by_key(None, "18001"), None);
    assert_eq!(context.region_parent(first), Some(state));
    assert_eq!(context.region_parent(state), None);
    assert_eq!(context.region_level::<Region>(state), Region::State);
    assert_eq!(context.region_level::<Region>(outside), Region::County);
    assert_eq!(Region::State.name(), "state");
    assert_eq!(Region::County.name(), "County");
    assert_eq!(context.region_name(second), "18003");
    assert_eq!(context.region_at(second, Region::State), Some(state));
    assert_eq!(context.region_at(second, Region::County), Some(second));
    assert_eq!(context.region_at(state, Region::County), None);
    assert_eq!(context.regions_at(Region::County), [first, second, outside]);
    assert_eq!(context.region_position(outside), 2);
    assert_eq!(context.region_position(state), 0);
    assert!(context.region_contains(state, second));
    assert!(context.region_contains(first, first));
    assert!(!context.region_contains(state, outside));
    assert!(!context.region_contains(first, state));

    let person = context.add_entity(Person).unwrap();
    assert_eq!(context.entity_region(person), None);
    assert_eq!(context.region_of(person, Region::County), None);
    context.set_region(person, second);
    assert_eq!(context.entity_region(person), Some(second));
    assert_eq!(context.region_of(person, Region::County), Some(second));
    assert_eq!(context.region_of(person, Region::State), Some(state));
    // Someone placed in a state has no county.
    context.set_region(person, state);
    assert_eq!(context.entity_region(person), Some(state));
    assert_eq!(context.region_of(person, Region::County), None);
}

#[test]
#[should_panic(expected = "a County region must be inside a state region")]
fn a_region_outside_the_level_above_panics() {
    let mut context = Context::new();
    context.region_for_key(Region::County, None, "18001");
}

#[test]
fn a_modifier_for_residents_covers_each_region_and_what_is_inside_it() {
    let (mut context, people) = three_people();
    let (state, counties) = regions(&mut context);
    for (person, county) in people.into_iter().zip(counties) {
        context.set_region(person, county);
    }
    let [in_first, in_second, outside] = people;
    context.set_property(in_second, WearsMask(true));
    context.set_property(outside, WearsMask(true));

    // A set of counties: one entry each.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_residents_of([counties[0], counties[1]]),
    );
    assert_eq!(context.infectiousness_multiplier(in_first), 0.5);
    assert_eq!(context.infectiousness_multiplier(in_second), 0.5);
    assert_eq!(context.infectiousness_multiplier(outside), 1.0);

    // Another strength in one of them replaces only that one.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.2)
            .for_residents_of([counties[1]]),
    );
    assert_eq!(context.infectiousness_multiplier(in_first), 0.5);
    assert_eq!(context.infectiousness_multiplier(in_second), 0.2);

    // The state covers its counties, but a more specific county entry
    // overrides it for the same kind and property list.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.75)
            .for_residents_of([state]),
    );
    assert_eq!(context.infectiousness_multiplier(in_first), 0.5);
    assert_eq!(context.infectiousness_multiplier(in_second), 0.2);
    assert_eq!(context.infectiousness_multiplier(outside), 1.0);

    // Clearing the first county falls back to the state entry.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new().for_residents_of([counties[0]]),
    );
    assert_eq!(context.infectiousness_multiplier(in_first), 0.75);
    assert_eq!(context.infectiousness_multiplier(in_second), 0.2);

    // Clearing the state too leaves only the second county.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new().for_residents_of([state]),
    );
    assert_eq!(context.infectiousness_multiplier(in_first), 1.0);
    assert_eq!(context.infectiousness_multiplier(in_second), 0.2);

    // A different kind on the state still multiplies with the county entry.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Advisory,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_residents_of([state]),
    );
    assert_eq!(context.infectiousness_multiplier(in_second), 0.1);

    // Someone who stops matching the properties is no longer covered.
    context.set_property(in_second, WearsMask(false));
    assert_eq!(context.infectiousness_multiplier(in_second), 1.0);
}

#[test]
fn a_modifier_in_regions_covers_attempts_in_groups_located_there() {
    let (mut context, [commuter, local, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 1.0);
    context.set_setting_alpha(Setting::Work, 1.0);
    // Both live in the first county; the commuter works outside the state.
    for person in [commuter, local] {
        context.set_region(person, counties[0]);
        let home = context.setting_group_for_key(Setting::Home, person);
        context.set_setting_group_region(home, counties[0]);
        context.add_setting_member(home, person);
    }
    let local_work = context.create_setting_group(Setting::Work);
    context.set_setting_group_region(local_work, counties[1]);
    context.add_setting_member(local_work, local);
    let outside_work = context.create_setting_group(Setting::Work);
    context.set_setting_group_region(outside_work, counties[2]);
    context.add_setting_member(outside_work, commuter);
    assert_eq!(context.setting_group_region(local_work), Some(counties[1]));

    // Masks at work anywhere in the state, for everyone.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.25)
            .in_settings([Setting::Work])
            .in_regions([state]),
    );
    assert_eq!(
        context.setting_infectiousness_modifier(local, Setting::Work),
        0.5
    );
    assert_eq!(
        context.setting_susceptibility_modifier(local, Setting::Work, &()),
        0.25
    );
    assert_eq!(
        context.setting_infectiousness_modifier(commuter, Setting::Work),
        1.0
    );
    // Homes are in the state too, but the modifier is limited to work.
    assert_eq!(
        context.setting_infectiousness_modifier(local, Setting::Home),
        1.0
    );
    // Not part of the general multiplier or the forecast.
    assert_eq!(context.infectiousness_multiplier(local), 1.0);

    // Without `in_settings` it covers every kind of setting in the region.
    context.set_modifier(
        with!(Person),
        Advisory,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .in_regions([counties[0]]),
    );
    assert_eq!(
        context.setting_susceptibility_modifier(local, Setting::Home, &()),
        0.5
    );
    assert_eq!(
        context.setting_susceptibility_modifier(local, Setting::Work, &()),
        0.25
    );
    // Someone with no group of the kind has no place.
    assert_eq!(
        context.setting_susceptibility_modifier(local, Setting::School, &()),
        1.0
    );
}

#[test]
fn factors_above_one_on_nested_regions_bound_by_the_largest() {
    let (mut context, [person, _, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_region(person, counties[0]);
    context.seed_infection(person);
    let boost = |factor, region| {
        TransmissionModifier::new()
            .infectiousness(factor)
            .for_residents_of([region])
    };
    context.set_modifier(with!(Person), Advisory, boost(2.0, counties[0]));
    context.set_modifier(with!(Person), Advisory, boost(1.5, counties[1]));
    // Only one entry in the table applies, so the bound is the max across all levels.
    assert_eq!(forecast_rate(&context, person), 2.0);
    context.set_modifier(with!(Person), Advisory, boost(3.0, state));
    assert_eq!(forecast_rate(&context, person), 3.0);
    // County overrides state for the person living in counties[0].
    assert_eq!(context.infectiousness_multiplier(person), 2.0);
}

#[test]
#[should_panic(expected = "not both")]
fn residents_and_places_together_panic() {
    let mut context = Context::new();
    let (state, _) = regions(&mut context);
    let _ = TransmissionModifier::<Person>::new()
        .for_residents_of([state])
        .in_regions([state]);
}

#[test]
fn a_modifier_in_layers_covers_attempts_along_those_layers() {
    let (mut context, [masked, unmasked, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_region(masked, counties[0]);
    context.set_region(unmasked, counties[2]);
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.25)
            .in_layers([Contact::Coworker]),
    );
    assert_eq!(
        context.layer_infectiousness_modifier(masked, Contact::Coworker, None),
        0.5
    );
    assert_eq!(
        context.layer_susceptibility_modifier(masked, Contact::Coworker, None, &()),
        0.25
    );
    assert_eq!(
        context.layer_infectiousness_modifier(masked, Contact::Family, None),
        1.0
    );
    assert_eq!(
        context.layer_infectiousness_modifier(unmasked, Contact::Coworker, None),
        1.0
    );
    // Another network's layer with the same index is not covered.
    assert_eq!(
        context.layer_infectiousness_modifier(masked, Partner, None),
        1.0
    );
    // Nor is a setting, the general multiplier or the forecast.
    assert_eq!(
        context.setting_infectiousness_modifier(masked, Setting::Home),
        1.0
    );
    assert_eq!(context.infectiousness_multiplier(masked), 1.0);

    // Residents of a region, along one layer.
    context.set_modifier(
        with!(Person),
        Advisory,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .for_residents_of([state])
            .in_layers([Contact::Family]),
    );
    assert_eq!(
        context.layer_susceptibility_modifier(masked, Contact::Family, None, &()),
        0.5
    );
    assert_eq!(
        context.layer_susceptibility_modifier(unmasked, Contact::Family, None, &()),
        1.0
    );
    assert_eq!(
        context.layer_susceptibility_modifier(masked, Contact::Coworker, None, &()),
        0.25
    );
}

#[test]
fn a_modifier_in_regions_covers_edges_located_there() {
    let (mut context, [person, _, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_layers([Contact::Coworker])
            .in_regions([state]),
    );
    let read = |place| context.layer_infectiousness_modifier(person, Contact::Coworker, place);
    assert_eq!(read(Some(counties[0])), 0.5);
    assert_eq!(read(Some(state)), 0.5);
    assert_eq!(read(Some(counties[2])), 1.0);
    // An edge with no place is in no region.
    assert_eq!(read(None), 1.0);
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Family, Some(counties[0])),
        1.0
    );
}

#[test]
fn a_modifier_in_regions_alone_covers_settings_and_layers_there() {
    let (mut context, [person, _, _]) = three_people();
    let (_, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Work, 1.0);
    let work = context.create_setting_group(Setting::Work);
    context.set_setting_group_region(work, counties[0]);
    context.add_setting_member(work, person);
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .in_regions([counties[0]]),
    );
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::Work, &()),
        0.5
    );
    assert_eq!(
        context.layer_susceptibility_modifier(person, Contact::Family, Some(counties[0]), &()),
        0.5
    );
}

#[test]
fn a_modifier_in_settings_and_layers_covers_either() {
    let (mut context, [person, _, _]) = three_people();
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_settings([Setting::Work])
            .in_layers([Contact::Coworker]),
    );
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::Work),
        0.5
    );
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::Home),
        1.0
    );
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Coworker, None),
        0.5
    );
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Family, None),
        1.0
    );
}

#[test]
fn a_modifier_in_settings_does_not_cover_another_setting_type() {
    let (mut context, [person, _, _]) = three_people();
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_settings([Setting::Home]),
    );
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::Home),
        0.5
    );
    // Index 0 of a different SettingKind type must not match.
    assert_eq!(
        context.setting_infectiousness_modifier(person, OtherSetting::Club),
        1.0
    );
}

#[test]
fn replacing_general_with_per_attempt_entry_updates_both_paths() {
    let (mut context, [person, _, _]) = three_people();
    // Start as a general modifier.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.4),
    );
    assert_eq!(context.infectiousness_multiplier(person), 0.5);
    assert_eq!(context.susceptibility_multiplier(person, &()), 0.4);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        1.0
    );

    // Replace the same key with a per-attempt modifier.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .in_settings([Setting::School]),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(context.susceptibility_multiplier(person, &()), 1.0);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        0.25
    );
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::School, &()),
        1.0
    );

    // Replace back with a general modifier.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new().susceptibility(0.75),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(context.susceptibility_multiplier(person, &()), 0.75);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        1.0
    );
}

#[test]
fn empty_region_lists_are_no_ops_and_repeated_region_calls_replace() {
    let (mut context, [person, other, _]) = three_people();
    let (_, counties) = regions(&mut context);
    context.set_region(person, counties[0]);
    context.set_region(other, counties[1]);

    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_residents_of([]),
    );
    context.set_modifier(
        with!(Person),
        Advisory,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_regions([]),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::Home),
        1.0
    );

    // Calling for_residents_of twice replaces the first list.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_residents_of([counties[0]])
            .for_residents_of([counties[1]]),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(context.infectiousness_multiplier(other), 0.5);
}

#[test]
#[should_panic(expected = "regions were made with another level type")]
fn reading_region_with_wrong_level_type_panics() {
    let mut context = Context::new();
    let (state, _) = regions(&mut context);
    let _ = context.region_level::<OtherRegion>(state);
}

#[test]
fn clear_modifier_removes_all_entries_of_that_kind_only() {
    let (mut context, [masked, unmasked, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_region(masked, counties[0]);
    context.set_region(unmasked, counties[1]);
    context.seed_infection(masked);

    // Multiple entries of Mandate across different targets, regions, and settings.
    context.set_modifier(
        with!(Person, WearsMask(true)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(2.0)
            .for_residents_of([counties[0]]),
    );
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_settings([Setting::School])
            .for_residents_of([state]),
    );
    // Another kind and a per-person Mandate should survive clear_modifier(Mandate).
    context.set_modifier(
        with!(Person),
        Advisory,
        TransmissionModifier::new().infectiousness(0.5),
    );
    context.set_modifier(
        masked,
        Mandate,
        TransmissionModifier::new().infectiousness(0.25),
    );

    assert_eq!(forecast_rate(&context, masked), 2.0);
    assert_eq!(context.infectiousness_multiplier(masked), 2.0 * 0.5 * 0.25);
    assert_eq!(
        context.setting_infectiousness_modifier(unmasked, Setting::School),
        0.5
    );

    context.clear_modifier(Mandate);

    assert_eq!(forecast_rate(&context, masked), 1.0);
    assert_eq!(context.infectiousness_multiplier(masked), 0.5 * 0.25);
    assert_eq!(
        context.setting_infectiousness_modifier(unmasked, Setting::School),
        1.0
    );
}

#[test]
fn clock_time_limits_both_sides_to_simulation_time() {
    let (mut context, [masked, _, _]) = three_people();
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility_fn(|_, _, _, ()| 0.2)
            .clock_time(10.0..20.0),
    );
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(15.0..),
    );
    let seen = Rc::new(RefCell::new(Vec::new()));
    for time in [5.0, 10.0, 15.0, 20.0] {
        let seen = Rc::clone(&seen);
        context.add_plan(time, move |context| {
            seen.borrow_mut().push((
                context.infectiousness_multiplier(masked),
                context.susceptibility_multiplier(masked, &()),
            ));
        });
    }
    context.execute();
    assert_eq!(
        *seen.borrow(),
        [(1.0, 1.0), (0.5, 0.2), (0.25, 0.2), (0.5, 1.0),]
    );
}

#[test]
#[should_panic(expected = "must be before end")]
fn clock_time_rejects_empty_half_open_range() {
    let _ = TransmissionModifier::<Person>::new()
        .infectiousness(0.5)
        .clock_time(10.0..10.0);
}

#[test]
#[should_panic(expected = "time bound must be finite")]
fn clock_time_rejects_non_finite_bound() {
    let _ = TransmissionModifier::<Person>::new()
        .infectiousness(0.5)
        .clock_time(f64::NAN..20.0);
}

#[test]
fn a_local_clock_time_modifier_overrides_a_broader_one_then_hands_back() {
    let (mut context, [person, _, outside]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_region(person, counties[0]);
    context.set_region(outside, counties[2]);

    // Global baseline, state override, and timed county override of the same kind.
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new().infectiousness(0.8),
    );
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.6)
            .for_residents_of([state]),
    );
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.4)
            .for_residents_of([counties[0]])
            .clock_time(10.0..20.0),
    );

    let seen = Rc::new(RefCell::new(Vec::new()));
    for time in [5.0, 15.0, 25.0] {
        let seen = Rc::clone(&seen);
        context.add_plan(time, move |context| {
            seen.borrow_mut().push((
                context.infectiousness_multiplier(person),
                context.infectiousness_multiplier(outside),
            ));
        });
    }
    context.execute();
    assert_eq!(*seen.borrow(), [(0.6, 0.8), (0.4, 0.8), (0.6, 0.8)]);
}

#[test]
fn itinerary_modifiers_redirect_weights_by_property_region_and_setting_place() {
    let (mut context, [commuter, local, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 0.5);
    context.set_setting_alpha(Setting::Work, 0.5);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.4),
        (Setting::School, 0.3),
        (Setting::Work, 0.3),
    ]));

    // Both live in county 0; commuter's school is in county 2 (outside state),
    // local's school is in county 1 (inside state).
    for person in [commuter, local] {
        context.set_region(person, counties[0]);
        let home = context.setting_group_for_key(Setting::Home, person);
        context.set_setting_group_region(home, counties[0]);
        context.add_setting_member(home, person);
        let work = context.setting_group_for_key(Setting::Work, person);
        context.set_setting_group_region(work, counties[0]);
        context.add_setting_member(work, person);
    }
    let in_state_school = context.create_setting_group(Setting::School);
    context.set_setting_group_region(in_state_school, counties[1]);
    context.add_setting_member(in_state_school, local);
    let out_of_state_school = context.create_setting_group(Setting::School);
    context.set_setting_group_region(out_of_state_school, counties[2]);
    context.add_setting_member(out_of_state_school, commuter);

    // Close schools located anywhere in the state.
    context.set_itinerary_modifier_for(
        with!(Person),
        Mandate,
        ItineraryModifier::new()
            .redirect(Setting::School, Setting::Home, 1.0)
            .where_setting_in(Setting::School, [state]),
    );
    let local_it = context.itinerary::<Setting>(local).unwrap();
    let commuter_it = context.itinerary::<Setting>(commuter).unwrap();
    assert!((local_it.ratio(Setting::Home) - 0.7).abs() < 1e-12);
    assert_eq!(local_it.ratio(Setting::School), 0.0);
    assert!((local_it.ratio(Setting::Work) - 0.3).abs() < 1e-12);
    // Commuter's school is outside the state, so their itinerary is unchanged.
    assert!((commuter_it.ratio(Setting::Home) - 0.4).abs() < 1e-12);
    assert!((commuter_it.ratio(Setting::School) - 0.3).abs() < 1e-12);

    // Sampled settings never pick the closed school for `local`.
    for _ in 0..50 {
        assert_ne!(
            context.sample_setting::<Setting>(local),
            Some(Setting::School)
        );
    }

    // Layer a second kind (Advisory) reducing Work by 50% for residents of county 0.
    context.set_itinerary_modifier_for(
        with!(Person),
        Advisory,
        ItineraryModifier::new()
            .redirect(Setting::Work, Setting::Home, 0.5)
            .for_residents_of([counties[0]]),
    );
    let local_it = context.itinerary::<Setting>(local).unwrap();
    assert!((local_it.ratio(Setting::Home) - 0.85).abs() < 1e-12);
    assert_eq!(local_it.ratio(Setting::School), 0.0);
    assert!((local_it.ratio(Setting::Work) - 0.15).abs() < 1e-12);

    // Clearing Mandate reopens the school while keeping Advisory.
    context.clear_itinerary_modifier::<Setting, _>(Mandate);
    let local_it = context.itinerary::<Setting>(local).unwrap();
    assert!((local_it.ratio(Setting::Home) - 0.55).abs() < 1e-12);
    assert!((local_it.ratio(Setting::School) - 0.3).abs() < 1e-12);
    assert!((local_it.ratio(Setting::Work) - 0.15).abs() < 1e-12);
}

#[test]
fn itinerary_modifiers_layer_overflowing_redirects_and_respect_clock_time() {
    let (mut context, [person, _, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_region(person, counties[0]);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.4),
        (Setting::School, 0.6),
    ]));

    // Two kinds redirecting School -> Home by 0.6 and 0.8 (sum 1.4 -> normalized to 1.0).
    context.set_itinerary_modifier_for(
        with!(Person),
        Mandate,
        ItineraryModifier::new()
            .redirect(Setting::School, Setting::Home, 0.6)
            .for_residents_of([state]),
    );
    context.set_itinerary_modifier_for(
        with!(Person),
        Advisory,
        ItineraryModifier::new()
            .redirect(Setting::School, Setting::Home, 0.8)
            .for_residents_of([counties[0]])
            .clock_time(10.0..20.0),
    );

    let seen = Rc::new(RefCell::new(Vec::new()));
    for time in [5.0, 15.0, 25.0] {
        let seen = Rc::clone(&seen);
        context.add_plan(time, move |context| {
            let it = context.itinerary::<Setting>(person).unwrap();
            seen.borrow_mut().push((
                (it.ratio(Setting::Home) * 100.0).round() as u32,
                (it.ratio(Setting::School) * 100.0).round() as u32,
            ));
        });
    }
    context.execute();
    // Day 5: 0.4 + 0.6 * 0.6 = 0.76 Home, 0.24 School.
    // Day 15: both active -> 100% of School moves to Home (1.00 Home, 0.00 School).
    // Day 25: Advisory ended -> back to 0.76 Home, 0.24 School.
    assert_eq!(*seen.borrow(), [(76, 24), (100, 0), (76, 24)]);
}

#[test]
#[should_panic(expected = "exceeding 1.0")]
fn itinerary_modifier_redirects_summing_above_one_panic() {
    let _ = ItineraryModifier::new()
        .redirect(Setting::School, Setting::Home, 0.6)
        .redirect(Setting::School, Setting::Work, 0.6);
}

#[test]
#[should_panic(expected = "not both")]
fn itinerary_modifier_residents_and_setting_place_panic() {
    let mut context = Context::new();
    let (state, _) = regions(&mut context);
    let _ = ItineraryModifier::new()
        .redirect(Setting::School, Setting::Home, 1.0)
        .for_residents_of([state])
        .where_setting_in(Setting::School, [state]);
}

#[test]
fn itinerary_modifiers_mask_out_non_member_settings_before_redirecting() {
    let (mut context, [adult, student, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 0.5);
    context.set_setting_alpha(Setting::Work, 0.5);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.25),
        (Setting::School, 0.25),
        (Setting::Work, 0.50),
    ]));

    // Both live in county 0 and belong to Home and Work; only `student` has a School group.
    for person in [adult, student] {
        context.set_region(person, counties[0]);
        let home = context.setting_group_for_key(Setting::Home, person);
        context.add_setting_member(home, person);
        let work = context.setting_group_for_key(Setting::Work, person);
        context.add_setting_member(work, person);
    }
    let school = context.create_setting_group(Setting::School);
    context.add_setting_member(school, student);

    // Even before any itinerary modifier is registered, `itinerary()` masks out
    // settings `adult` does not belong to.
    let adult_before = context.itinerary::<Setting>(adult).unwrap();
    assert!((adult_before.ratio(Setting::Home) - (1.0 / 3.0)).abs() < 1e-12);
    assert_eq!(adult_before.ratio(Setting::School), 0.0);
    assert!((adult_before.ratio(Setting::Work) - (2.0 / 3.0)).abs() < 1e-12);

    // Statewide School -> Home redirect must not shift phantom School weight for `adult`.
    context.set_itinerary_modifier_for(
        with!(Person),
        Mandate,
        ItineraryModifier::new()
            .redirect(Setting::School, Setting::Home, 1.0)
            .for_residents_of([state]),
    );

    let adult_it = context.itinerary::<Setting>(adult).unwrap();
    // Adult only has Home (0.25) and Work (0.50), renormalized to 1/3 and 2/3.
    assert!((adult_it.ratio(Setting::Home) - (1.0 / 3.0)).abs() < 1e-12);
    assert_eq!(adult_it.ratio(Setting::School), 0.0);
    assert!((adult_it.ratio(Setting::Work) - (2.0 / 3.0)).abs() < 1e-12);

    let student_it = context.itinerary::<Setting>(student).unwrap();
    assert!((student_it.ratio(Setting::Home) - 0.50).abs() < 1e-12);
    assert_eq!(student_it.ratio(Setting::School), 0.0);
    assert!((student_it.ratio(Setting::Work) - 0.50).abs() < 1e-12);
}

#[test]
fn keyed_deactivation_handles_overlapping_interventions_independently() {
    let (mut context, [person, coworker, _]) = three_people();
    context.set_setting_alpha(Setting::Work, 1.0);
    let work = context.create_setting_group(Setting::Work);
    context.add_setting_member(work, person);
    context.add_setting_member(work, coworker);

    assert!(context.is_setting_member_active(person, Setting::Work));
    assert_eq!(context.setting_group_size(coworker, Setting::Work), 2);

    // Two overlapping interventions deactivate `person` in Work:
    // first Mandate deactivates `person`, then Advisory iterates all members
    // (including already-inactive `person`) so `person` is held by both.
    context.deactivate_setting_member_for(person, Setting::Work, Mandate);
    context.deactivate_setting_member_for(person, Setting::Work, Mandate); // idempotent
    assert_eq!(context.setting_group_active_members(work), vec![coworker]);
    assert_eq!(context.setting_group_members(work).len(), 2);
    for member in context.setting_group_members(work) {
        if member == person {
            context.deactivate_setting_member_for(member, Setting::Work, Advisory);
        }
    }
    assert!(!context.is_setting_member_active(person, Setting::Work));
    assert_eq!(context.setting_group_size(coworker, Setting::Work), 1);

    // Clearing Mandate keeps `person` inactive because Advisory is still active.
    context.activate_setting_member_for(person, Setting::Work, Mandate);
    assert!(!context.is_setting_member_active(person, Setting::Work));
    assert_eq!(context.setting_group_size(coworker, Setting::Work), 1);

    // Clearing Advisory via `setting_group_members` finds and reactivates `person`.
    for member in context.setting_group_members(work) {
        context.activate_setting_member_for(member, Setting::Work, Advisory);
    }
    assert!(context.is_setting_member_active(person, Setting::Work));
    assert_eq!(context.setting_group_size(coworker, Setting::Work), 2);
    assert_eq!(context.setting_group_active_members(work).len(), 2);
}

#[test]
fn setting_iterators_fused_sampling_and_bulk_helpers() {
    let (mut context, [a, b, c]) = three_people();
    let (_state, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::Work, 1.0);
    context.reserve_setting_members::<Setting>(3);

    // `setting_group_for_key_in_region` sets region on creation and keeps it on reuse.
    let home = context.setting_group_for_key_in_region(Setting::Home, "HH1", counties[0]);
    let same_home = context.setting_group_for_key_in_region(Setting::Home, "HH1", counties[1]);
    assert_eq!(home, same_home);
    assert_eq!(context.setting_group_region(home), Some(counties[0]));

    for person in [a, b, c] {
        context.add_setting_member(home, person);
    }
    let pop_work = context.create_population_setting_group(Setting::Work);
    context.deactivate_setting_member(c, Setting::Home);

    let all: Vec<_> = context.setting_group_members_iter(home).collect();
    let active: Vec<_> = context.setting_group_active_members_iter(home).collect();
    assert_eq!(all.len(), 3);
    assert_eq!(active.len(), 2);
    assert!(!active.contains(&c));
    assert_eq!(context.setting_group_members_iter(pop_work).count(), 3);
    assert_eq!(
        context.setting_group_active_members_iter(pop_work).count(),
        3
    );

    // Fused sampling returns matching group and multiplier, and group contact draws another active member.
    context.set_itinerary_assignment(Itinerary::new([(Setting::Home, 1.0)]));
    let (setting, group, mult) = context
        .sample_setting_with_multiplier::<Setting>(a)
        .unwrap();
    assert_eq!(setting, Setting::Home);
    assert_eq!(group, home);
    assert_eq!(mult, context.setting_group_multiplier(home));
    assert_eq!(mult, 1.0);
    assert_eq!(context.sample_setting_group_contact(a, home), Some(b));
}

#[test]
fn where_setting_in_applies_to_deactivated_setting_members() {
    let (mut context, [worker, _, _]) = three_people();
    let (_state, counties) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::Work, 1.0);
    context.set_setting_alpha(Setting::School, 1.0);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.25),
        (Setting::Work, 0.50),
        (Setting::School, 0.25),
    ]));

    let home = context.create_setting_group(Setting::Home);
    let work = context.create_setting_group(Setting::Work);
    let school = context.create_setting_group(Setting::School);
    context.set_setting_group_region(work, counties[0]);
    context.add_setting_member(home, worker);
    context.add_setting_member(work, worker);
    context.add_setting_member(school, worker);

    // Deactivate `worker` in Work and redirect Work -> Home for workplaces in counties[0].
    context.deactivate_setting_member_for(worker, Setting::Work, Mandate);
    context.set_itinerary_modifier_for(
        with!(Person),
        Mandate,
        ItineraryModifier::new()
            .redirect(Setting::Work, Setting::Home, 1.0)
            .where_setting_in(Setting::Work, [counties[0]]),
    );

    let it = context.itinerary::<Setting>(worker).unwrap();
    assert!((it.ratio(Setting::Home) - 0.75).abs() < 1e-12);
    assert_eq!(it.ratio(Setting::Work), 0.0);
    assert!((it.ratio(Setting::School) - 0.25).abs() < 1e-12);
}

/// Read `read` at each of `times` and return what it gave.
fn values_at(
    context: &mut Context,
    times: &[f64],
    read: impl Fn(&Context) -> f64 + Clone + 'static,
) -> Rc<RefCell<Vec<f64>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    for &time in times {
        let seen = Rc::clone(&seen);
        let read = read.clone();
        context.add_plan(time, move |context| seen.borrow_mut().push(read(context)));
    }
    seen
}

#[test]
fn a_step_function_on_a_query_counts_from_when_the_modifier_took_effect() {
    let (mut context, [person, _, _]) = three_people();
    let steps = || StepFn::new(0.5).step_at(2.0, 0.25);
    // Set at time 5, so the step is at 7.
    context.add_plan(5.0, move |context| {
        context.set_modifier(
            with!(Person, County(1)),
            Mandate,
            TransmissionModifier::new().infectiousness(steps()),
        );
    });
    // Set now for a window that opens at 10, so the step is at 12.
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new()
            .susceptibility(steps())
            .clock_time(10.0..),
    );
    let times = [4.0, 6.0, 8.0, 11.0, 13.0];
    let infectiousness = values_at(&mut context, &times, move |context| {
        context.infectiousness_multiplier(person)
    });
    let susceptibility = values_at(&mut context, &times, move |context| {
        context.susceptibility_multiplier(person, &())
    });
    context.execute();
    assert_eq!(*infectiousness.borrow(), [1.0, 0.5, 0.25, 0.25, 0.25]);
    assert_eq!(*susceptibility.borrow(), [1.0, 1.0, 1.0, 0.5, 0.25]);
}

#[test]
fn a_closure_on_a_query_reads_the_person_and_the_time_since_it_took_effect() {
    let (mut context, [masked, unmasked, elsewhere]) = three_people();
    context.set_modifier(
        with!(Person, County(1)),
        Mandate,
        TransmissionModifier::new()
            .infectiousness_fn(|context, person, elapsed| {
                let WearsMask(wears_mask) = context.get_property(person);
                if wears_mask && elapsed >= 2.0 {
                    0.25
                } else {
                    0.5
                }
            })
            .susceptibility_fn(|_, _, elapsed, ()| if elapsed < 2.0 { 0.5 } else { 1.0 }),
    );
    let times = [1.0, 3.0];
    let of_masked = values_at(&mut context, &times, move |context| {
        context.infectiousness_multiplier(masked)
    });
    let of_unmasked = values_at(&mut context, &times, move |context| {
        context.infectiousness_multiplier(unmasked)
    });
    let of_elsewhere = values_at(&mut context, &times, move |context| {
        context.infectiousness_multiplier(elsewhere)
    });
    let susceptibility = values_at(&mut context, &times, move |context| {
        context.susceptibility_multiplier(masked, &())
    });
    context.execute();
    assert_eq!(*of_masked.borrow(), [0.5, 0.25]);
    assert_eq!(*of_unmasked.borrow(), [0.5, 0.5]);
    assert_eq!(*of_elsewhere.borrow(), [1.0, 1.0]);
    assert_eq!(*susceptibility.borrow(), [0.5, 1.0]);
}

#[test]
fn a_closure_with_a_max_on_a_query_is_forecast_at_its_max() {
    let (mut context, [person, _, _]) = three_people();
    context.seed_infection(person);
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new().infectiousness_fn_with_max(3.0, |_, _, elapsed| {
            if elapsed < 1.0 {
                1.0
            } else {
                3.0
            }
        }),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(forecast_rate(&context, person), 3.0);
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new(),
    );
    assert_eq!(forecast_rate(&context, person), 1.0);
}

#[test]
fn an_outbreak_with_a_closure_above_one_on_a_query_stays_within_its_forecast() {
    let mut context = Context::new();
    context.init_random(3);
    for index in 0..300u32 {
        let county = (index % 3) as u8;
        context.add_entity(with!(Person, County(county))).unwrap();
    }
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new().infectiousness_fn_with_max(2.5, |_, _, elapsed| {
            if elapsed < 2.0 {
                0.2
            } else if elapsed < 6.0 {
                2.5
            } else {
                0.5
            }
        }),
    );
    context.setup_transmission_loop();
    context.seed_infections(Person, 3);
    // The loop panics if an attempt's rate is above what it was forecast at.
    context.execute();
}

#[test]
fn a_persons_modifier_limited_to_settings_is_read_only_for_those_settings() {
    let (mut context, [person, other, _]) = three_people();
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.25)
            .in_settings([Setting::School]),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(context.susceptibility_multiplier(person, &()), 1.0);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        0.5
    );
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::School, &()),
        0.25
    );
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::Home),
        1.0
    );
    assert_eq!(
        context.setting_infectiousness_modifier(other, Setting::School),
        1.0
    );

    // It combines with an entry set on a query.
    context.set_modifier(
        with!(Person, County(1)),
        Advisory,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_settings([Setting::School]),
    );
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        0.25
    );
    assert_eq!(
        context.setting_infectiousness_modifier(other, Setting::School),
        0.5
    );

    // Setting the kind again without a limit moves it to the general
    // multiplier.
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(context.infectiousness_multiplier(person), 0.5);
    assert_eq!(
        context.setting_infectiousness_modifier(person, Setting::School),
        0.5
    );
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::School, &()),
        1.0
    );
    context.remove_modifier(person, Mandate);
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
}

#[test]
fn a_persons_modifier_in_layers_and_regions_covers_attempts_there() {
    let (mut context, [person, other, _]) = three_people();
    let (state, counties) = regions(&mut context);
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .in_layers([Contact::Coworker])
            .in_regions([state]),
    );
    assert_eq!(context.infectiousness_multiplier(person), 1.0);
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Coworker, Some(counties[0])),
        0.5
    );
    // Outside the state, nowhere, another layer, another person.
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Coworker, Some(counties[2])),
        1.0
    );
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Coworker, None),
        1.0
    );
    assert_eq!(
        context.layer_infectiousness_modifier(person, Contact::Family, Some(counties[0])),
        1.0
    );
    assert_eq!(
        context.layer_infectiousness_modifier(other, Contact::Coworker, Some(counties[0])),
        1.0
    );

    // Regions alone cover settings and layers located there.
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::Work, 1.0);
    let home = context.create_setting_group(Setting::Home);
    context.set_setting_group_region(home, counties[0]);
    context.add_setting_member(home, person);
    let work = context.create_setting_group(Setting::Work);
    context.set_setting_group_region(work, counties[1]);
    context.add_setting_member(work, person);
    context.set_modifier(
        person,
        Advisory,
        TransmissionModifier::new()
            .susceptibility(0.25)
            .in_regions([counties[1]]),
    );
    assert_eq!(context.susceptibility_multiplier(person, &()), 1.0);
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::Work, &()),
        0.25
    );
    assert_eq!(
        context.setting_susceptibility_modifier(person, Setting::Home, &()),
        1.0
    );
    assert_eq!(
        context.layer_susceptibility_modifier(person, Contact::Family, Some(counties[1]), &()),
        0.25
    );
}

#[test]
fn a_persons_modifier_limited_to_settings_follows_its_clock_time() {
    let (mut context, [person, _, _]) = three_people();
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new()
            .infectiousness(StepFn::new(0.5).step_at(2.0, 0.25))
            .in_settings([Setting::School])
            .clock_time(5.0..10.0),
    );
    let seen = values_at(&mut context, &[4.0, 6.0, 8.0, 11.0], move |context| {
        context.setting_infectiousness_modifier(person, Setting::School)
    });
    context.execute();
    assert_eq!(*seen.borrow(), [1.0, 0.5, 0.25, 1.0]);
}

#[test]
#[should_panic(expected = "must stay at or below 1")]
fn a_persons_setting_modifier_above_one_panics() {
    let (mut context, [person, _, _]) = three_people();
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new()
            .infectiousness(1.5)
            .in_settings([Setting::School]),
    );
}

#[test]
#[should_panic(expected = "for_residents_of is for a modifier set on a query")]
fn residents_of_a_region_on_one_person_panics() {
    let (mut context, [person, _, _]) = three_people();
    let (state, _) = regions(&mut context);
    context.set_modifier(
        person,
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_residents_of([state]),
    );
}

#[test]
#[should_panic(expected = "for_current_infection is for a modifier set on one person")]
fn the_current_infection_on_a_query_panics() {
    let (mut context, _) = three_people();
    context.set_modifier(
        with!(Person),
        Mandate,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .for_current_infection(),
    );
}
