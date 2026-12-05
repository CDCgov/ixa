#![cfg(feature = "core_epi")]

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

define_entity!(Person);
define_settings!(Setting for Person { Home, Work });
define_regions!(Region { State = "state", County });
define_regions!(OtherRegion { Nation });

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
    context.set_region(person, state);
    assert_eq!(context.entity_region(person), Some(state));
    assert_eq!(context.region_of(person, Region::County), None);

    context.set_setting_alpha(Setting::Work, 1.0);
    let work = context.create_setting_group(Setting::Work);
    assert_eq!(context.setting_group_region(work), None);
    context.set_setting_group_region(work, first);
    assert_eq!(context.setting_group_region(work), Some(first));
}

#[test]
#[should_panic(expected = "a County region must be inside a state region")]
fn a_region_outside_the_level_above_panics() {
    let mut context = Context::new();
    context.region_for_key(Region::County, None, "18001");
}

#[test]
#[should_panic(expected = "regions were made with another level type")]
fn reading_region_with_wrong_level_type_panics() {
    let mut context = Context::new();
    let (state, _) = regions(&mut context);
    let _ = context.region_level::<OtherRegion>(state);
}

#[test]
fn setting_groups_in_region_indexes_groups_by_region_and_ancestors() {
    let mut context = Context::new();
    let (state, [first, second, outside]) = regions(&mut context);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::Work, 1.0);

    let work_a = context.create_setting_group(Setting::Work);
    let work_b = context.create_setting_group(Setting::Work);
    let home_a = context.create_setting_group(Setting::Home);
    assert!(context
        .setting_groups_in_region(Setting::Work, first)
        .is_empty());

    context.set_setting_group_region(work_a, first);
    context.set_setting_group_region(work_b, second);
    context.set_setting_group_region(home_a, first);

    assert_eq!(
        context.setting_groups_in_region(Setting::Work, first),
        &[work_a]
    );
    assert_eq!(
        context.setting_groups_in_region(Setting::Home, first),
        &[home_a]
    );
    assert_eq!(
        context.setting_groups_in_region(Setting::Work, state),
        &[work_a, work_b]
    );
    assert!(context
        .setting_groups_in_region(Setting::Work, outside)
        .is_empty());

    // Reassigning a group updates both old and new region indices without duplicates.
    context.set_setting_group_region(work_a, first);
    assert_eq!(
        context.setting_groups_in_region(Setting::Work, first),
        &[work_a]
    );
    context.set_setting_group_region(work_a, outside);
    assert!(context
        .setting_groups_in_region(Setting::Work, first)
        .is_empty());
    assert_eq!(
        context.setting_groups_in_region(Setting::Work, state),
        &[work_b]
    );
    assert_eq!(
        context.setting_groups_in_region(Setting::Work, outside),
        &[work_a]
    );
}
