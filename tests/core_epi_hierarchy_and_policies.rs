//! End-to-end tests for:
//! - Multi-parent DAG hierarchies with arbitrary non-`Copy` data (`define_hierarchy!`)
//! - Native weighted many-to-many setting memberships (`add_setting_member_weighted`),
//!   O(1) group closures (`set_setting_group_active`), and `Itinerary::redirect`
//! - `Place`, `set_modifier`, `set_policy`, and `define_modifier_group!` with
//!   `.clock_time(...)`, constant and `StepFn` factors, `.when(...)`, and
//!   `.when_place(...)`

use std::collections::HashSet;

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

define_entity!(Person);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    County,
    HealthZone,
    SchoolDistrict,
    School,
}

#[derive(Default)]
pub struct ZoneData {
    name: String,
    kind: Option<ZoneKind>,
    mask_factor: Option<StepFn>,
}

define_hierarchy!(pub Zone, data = ZoneData);

#[derive(Default)]
pub struct PlaceData {
    name: String,
    zone: Option<ZoneId>,
}

define_settings!(pub Setting for Person {
    Home = "home",
    School = "school",
    Workplace = "workplace",
}, data = PlaceData);

define_network!(HouseholdNet, Person, layers = { Household }, data = ZoneId);

define_property!(
    enum Role {
        Student,
        SupplyTeacher,
    },
    Person,
    default_const = Role::Student
);
define_property!(
    struct Vaccinated(bool),
    Person,
    default_const = Vaccinated(false)
);
define_property!(
    struct HomeZone(Option<ZoneId>),
    Person,
    default_const = HomeZone(None)
);

define_modifier!(SchoolSetPolicy);
define_modifier!(DistrictPolicy);
define_modifier!(CountyChildPolicy);
define_modifier!(ZoneStepPolicy);
define_modifier!(VaccinatedInfectionPolicy);
define_modifier!(PersonalAntiviral);
define_modifier!(Cough);

define_modifier_group!(Masking, Combine::HighestPriority);
define_modifier_group!(StrictVentilation, Combine::Min);
define_modifier_group!(
    CancelOnOverlap,
    Combine::Custom(|factors| if factors.len() > 1 { 1.0 } else { factors[0] })
);

define_modifier!(CountyMask);
define_modifier!(HealthDistrictMask);
define_modifier!(CountyExemption);
define_modifier!(CountyVentilation);
define_modifier!(HealthDistrictVentilation);

define_rng!(HybridRng);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HybridPlace {
    Household(ZoneId),
    Setting(Setting, SettingGroupId<Setting>),
}

#[derive(Default)]
struct TransmissionCounts {
    household: usize,
    school: usize,
    by_school: Vec<SettingGroupId<Setting>>,
    teachers_infected: usize,
}

define_data_plugin!(
    TransmissionCountsPlugin,
    TransmissionCounts,
    TransmissionCounts::default()
);

struct HybridModel;

impl InfectionManager<HybridModel> for Context {
    type Entity = Person;
    type Details = ();
    type Place = HybridPlace;

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(0.5, 8.0).into()
    }

    fn on_infected(
        &mut self,
        _infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<HybridPlace>,
    ) {
        let is_teacher = self.get_property::<Person, Role>(infectee) == Role::SupplyTeacher;
        let counts = self.get_data_mut(TransmissionCountsPlugin);
        if is_teacher && place.is_some() {
            counts.teachers_infected += 1;
        }
        match place {
            Some(HybridPlace::Household(_)) => counts.household += 1,
            Some(HybridPlace::Setting(Setting::School, group)) => {
                counts.school += 1;
                counts.by_school.push(group);
            }
            _ => {}
        }
    }
}

impl TransmissionManager<HybridModel> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        let household_rate = self.get_degree(HouseholdNet::Household, person) as f64;
        let settings_bound = self.max_setting_multiplier::<Setting>(person);
        household_rate + settings_bound
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), HybridPlace>> {
        let household_rate = self.get_degree(HouseholdNet::Household, person) as f64;
        let settings_bound = self.max_setting_multiplier::<Setting>(person);
        let max_total = household_rate + settings_bound;
        if max_total <= 0.0 {
            return None;
        }
        let base_rate = self.infectiousness_rate(person)?;

        if self.sample_bool(HybridRng, household_rate / max_total) {
            let total = base_rate * max_total;
            if !self.accept_proposal(person, total, forecast) {
                return None;
            }
            let edge = self.sample_edge(HybridRng, HouseholdNet::Household, person)?;
            Some(ContactAttempt::at(
                edge.neighbor,
                (),
                HybridPlace::Household(edge.data),
            ))
        } else {
            let (setting, group) = self.sample_setting::<Setting>(person)?;
            let multiplier = self.setting_member_multiplier(person, group);
            let total = base_rate * max_total * (multiplier / settings_bound);
            if !self.accept_proposal(person, total, forecast) {
                return None;
            }
            let contact = self.sample_setting_contact(person, group)?;
            Some(ContactAttempt::at(
                contact,
                (),
                HybridPlace::Setting(setting, group),
            ))
        }
    }
}

struct World {
    context: Context,
    county_q: ZoneId,
    health_zone_k: ZoneId,
    county_r: ZoneId,
    district_n: ZoneId,
    district_m: ZoneId,
    school_a_zone: ZoneId,
    school_b_zone: ZoneId,
    school_c_zone: ZoneId,
    home_teacher: SettingGroupId<Setting>,
    home_student: SettingGroupId<Setting>,
    workplace_q: SettingGroupId<Setting>,
    school_a: SettingGroupId<Setting>,
    school_b: SettingGroupId<Setting>,
    school_c: SettingGroupId<Setting>,
    student: PersonId,
    supply_teacher: PersonId,
    students_a: Vec<PersonId>,
    students_b: Vec<PersonId>,
    students_c: Vec<PersonId>,
}

fn zone_data(name: &str, kind: ZoneKind) -> ZoneData {
    ZoneData {
        name: name.into(),
        kind: Some(kind),
        mask_factor: None,
    }
}

fn build_world() -> World {
    let mut context = Context::new();
    context.init_random(42);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 0.5);
    context.set_setting_alpha(Setting::Workplace, 0.5);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.5),
        (Setting::School, 0.5),
    ]));

    let county_q = context.add_node(Zone, None, zone_data("Marion County", ZoneKind::County));
    let health_zone_k = context.add_node(
        Zone,
        None,
        zone_data("Central Health District", ZoneKind::HealthZone),
    );
    let county_r = context.add_node(Zone, None, zone_data("Hamilton County", ZoneKind::County));

    let district_n = context.add_node(
        Zone,
        [county_q, health_zone_k],
        zone_data("Northside District", ZoneKind::SchoolDistrict),
    );
    let district_m = context.add_node(
        Zone,
        [health_zone_k, county_r],
        zone_data("Riverview District", ZoneKind::SchoolDistrict),
    );

    let school_a_zone = context.add_node(
        Zone,
        Some(district_n),
        zone_data("Lincoln High", ZoneKind::School),
    );
    let school_b_zone = context.add_node(
        Zone,
        Some(district_m),
        zone_data("Oakridge Middle", ZoneKind::School),
    );
    let school_c_zone = context.add_node(
        Zone,
        Some(district_m),
        zone_data("Maple Elementary", ZoneKind::School),
    );

    let school_a = context.create_setting_group(
        Setting::School,
        PlaceData {
            name: "Lincoln High".into(),
            zone: Some(school_a_zone),
        },
    );
    let school_b = context.create_setting_group(
        Setting::School,
        PlaceData {
            name: "Oakridge Middle".into(),
            zone: Some(school_b_zone),
        },
    );
    let school_c = context.create_setting_group(
        Setting::School,
        PlaceData {
            name: "Maple Elementary".into(),
            zone: Some(school_c_zone),
        },
    );
    let home_student = context.create_setting_group(
        Setting::Home,
        PlaceData {
            name: "Student Home".into(),
            zone: Some(county_q),
        },
    );
    let home_teacher = context.create_setting_group(
        Setting::Home,
        PlaceData {
            name: "Teacher Home".into(),
            zone: Some(county_r),
        },
    );
    let workplace_q = context.create_setting_group(
        Setting::Workplace,
        PlaceData {
            name: "Marion County Office".into(),
            zone: Some(county_q),
        },
    );

    let supply_teacher = context
        .add_entity(with!(
            Person,
            Role::SupplyTeacher,
            Vaccinated(true),
            HomeZone(Some(county_r))
        ))
        .unwrap();
    let teacher_housemate = context
        .add_entity(with!(
            Person,
            Role::Student,
            Vaccinated(false),
            HomeZone(Some(county_r))
        ))
        .unwrap();
    context.add_setting_member(home_teacher, supply_teacher);
    context.add_setting_member(home_teacher, teacher_housemate);
    // 3:2 weight split of the 0.5 School itinerary share -> 0.3 Oakridge, 0.2 Maple.
    context.add_setting_member_weighted(school_b, supply_teacher, 3.0);
    context.add_setting_member_weighted(school_c, supply_teacher, 2.0);

    let mut students_a = Vec::new();
    for i in 0..10 {
        let person = context
            .add_entity(with!(
                Person,
                Role::Student,
                Vaccinated(i % 2 == 0),
                HomeZone(Some(county_q))
            ))
            .unwrap();
        context.add_setting_member(school_a, person);
        if i < 2 {
            context.add_setting_member(home_student, person);
        }
        students_a.push(person);
    }
    let student = students_a[0];

    let mut students_b = Vec::new();
    for _ in 0..10 {
        let person = context
            .add_entity(with!(
                Person,
                Role::Student,
                Vaccinated(false),
                HomeZone(Some(county_r))
            ))
            .unwrap();
        context.add_setting_member(school_b, person);
        students_b.push(person);
    }

    let mut students_c = Vec::new();
    for _ in 0..10 {
        let person = context
            .add_entity(with!(
                Person,
                Role::Student,
                Vaccinated(false),
                HomeZone(Some(county_r))
            ))
            .unwrap();
        context.add_setting_member(school_c, person);
        students_c.push(person);
    }

    context
        .add_edge_bidi(
            HouseholdNet::Household,
            supply_teacher,
            teacher_housemate,
            county_r,
        )
        .unwrap();
    for &[first, second] in students_a.as_chunks::<2>().0 {
        context
            .add_edge_bidi(HouseholdNet::Household, first, second, county_q)
            .unwrap();
    }

    World {
        context,
        county_q,
        health_zone_k,
        county_r,
        district_n,
        district_m,
        school_a_zone,
        school_b_zone,
        school_c_zone,
        home_teacher,
        home_student,
        workplace_q,
        school_a,
        school_b,
        school_c,
        student,
        supply_teacher,
        students_a,
        students_b,
        students_c,
    }
}

#[test]
fn dag_hierarchy_weighted_many_to_many_and_o1_school_closures() {
    let mut w = build_world();

    assert_eq!(w.context.node_data(w.district_n).name, "Northside District");
    assert_eq!(
        w.context.node_data(w.district_n).kind,
        Some(ZoneKind::SchoolDistrict)
    );
    assert_eq!(
        w.context.setting_group_data(w.school_a).name,
        "Lincoln High"
    );
    assert_eq!(
        w.context.parents_of(w.district_n),
        vec![w.county_q, w.health_zone_k]
    );
    assert!(w.context.hierarchy_contains(w.county_q, w.school_a_zone));
    assert!(w
        .context
        .hierarchy_contains(w.health_zone_k, w.school_a_zone));
    assert!(!w.context.hierarchy_contains(w.county_r, w.school_a_zone));

    assert!(w
        .context
        .hierarchy_contains(w.health_zone_k, w.school_b_zone));
    assert!(w.context.hierarchy_contains(w.county_r, w.school_b_zone));
    assert!(!w.context.hierarchy_contains(w.county_q, w.school_b_zone));
    assert!(w.context.hierarchy_contains(w.district_m, w.school_c_zone));

    let county_q = w.county_q;
    let student_q = Itinerary::new([(Setting::Home, 0.5), (Setting::School, 0.5)]);
    let teacher_r = Itinerary::new([(Setting::Home, 0.5), (Setting::School, 0.5)]);
    w.context
        .set_itinerary_assignment(move |ctx: &Context, person| {
            let role = ctx.get_property::<Person, Role>(person);
            let in_q = ctx
                .get_property::<Person, HomeZone>(person)
                .0
                .is_some_and(|z| ctx.hierarchy_contains(county_q, z));
            match (role, in_q) {
                (Role::Student, true) => student_q,
                _ => teacher_r,
            }
        });

    assert_eq!(
        w.context.setting_groups_of(w.student, Setting::School),
        vec![w.school_a]
    );
    assert_eq!(
        w.context
            .setting_groups_of(w.supply_teacher, Setting::School),
        vec![w.school_b, w.school_c]
    );

    let draws = 20_000;
    let (mut home_hits, mut b_hits, mut c_hits) = (0usize, 0usize, 0usize);
    for _ in 0..draws {
        match w
            .context
            .sample_setting::<Setting>(w.supply_teacher)
            .unwrap()
        {
            (_, g) if g == w.home_teacher => home_hits += 1,
            (_, g) if g == w.school_b => b_hits += 1,
            (_, g) if g == w.school_c => c_hits += 1,
            other => panic!("unexpected setting group {other:?}"),
        }
    }
    assert!((home_hits as f64 / draws as f64 - 0.5).abs() < 0.02);
    assert!((b_hits as f64 / draws as f64 - 0.3).abs() < 0.02);
    assert!((c_hits as f64 / draws as f64 - 0.2).abs() < 0.02);

    for school in [w.school_a, w.school_b] {
        w.context.set_setting_group_active(school, false);
    }
    assert_eq!(w.context.setting_group_size(w.school_a), 0);
    assert_eq!(w.context.setting_group_size(w.school_b), 0);
    assert!(w.context.setting_group_members(w.school_a).is_empty());
    assert!(w
        .context
        .setting_groups_of(w.student, Setting::School)
        .is_empty());
    assert_eq!(
        w.context
            .setting_groups_of(w.supply_teacher, Setting::School),
        vec![w.school_c]
    );

    for school in [w.school_a, w.school_b] {
        w.context.set_setting_group_active(school, true);
    }
    assert_eq!(w.context.setting_group_size(w.school_a), 10);
    assert_eq!(w.context.setting_group_size(w.school_b), 11);

    let target_counties = [w.county_q, w.county_r];
    for school in w.context.setting_groups(Setting::School) {
        let in_target = w.context.setting_group_data(school).zone.is_some_and(|z| {
            target_counties
                .iter()
                .any(|&county| w.context.hierarchy_contains(county, z))
        });
        if in_target {
            w.context.set_setting_group_active(school, false);
        }
    }
    assert_eq!(w.context.setting_group_size(w.school_a), 0);
    assert_eq!(w.context.setting_group_size(w.school_b), 0);
    assert_eq!(w.context.setting_group_size(w.school_c), 0);

    for school in w.context.setting_groups(Setting::School) {
        w.context.set_setting_group_active(school, true);
    }
    let hz_k = w.health_zone_k;
    for school in w.context.setting_groups(Setting::School) {
        if w.context
            .setting_group_data(school)
            .zone
            .is_some_and(|z| w.context.hierarchy_contains(hz_k, z))
        {
            w.context.set_setting_group_active(school, false);
        }
    }
    assert_eq!(w.context.setting_group_size(w.school_a), 0);
    assert_eq!(w.context.setting_group_size(w.school_b), 0);
    assert_eq!(w.context.setting_group_size(w.school_c), 0);
    for _ in 0..20 {
        assert_eq!(
            w.context.sample_setting::<Setting>(w.student),
            Some((Setting::Home, w.home_student))
        );
    }
}

#[test]
fn transmission_modifiers_match_attributes_places_hierarchies_and_infection_time() {
    let mut w = build_world();

    let target_schools: HashSet<SettingGroupId<Setting>> =
        [w.school_a, w.school_b].into_iter().collect();
    w.context.set_policy(
        SchoolSetPolicy,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(0.0..20.0)
            .when_place(move |_ctx, _person, place| {
                matches!(place, HybridPlace::Setting(Setting::School, g) if target_schools.contains(g))
            }),
    );

    let district_m = w.district_m;
    w.context.set_policy(
        DistrictPolicy,
        TransmissionModifier::new()
            .infectiousness(0.4)
            .when_place(move |ctx, _person, place| {
                matches!(place, HybridPlace::Setting(Setting::School, g)
                    if ctx.setting_group_data(*g).zone
                        .is_some_and(|z| ctx.hierarchy_contains(district_m, z)))
            }),
    );

    let county_q = w.county_q;
    w.context.set_policy(
        CountyChildPolicy,
        TransmissionModifier::new()
            .susceptibility(0.6)
            .when_place(move |ctx, _person, place| {
                matches!(place, HybridPlace::Setting(_, g)
                    if ctx.setting_group_data(*g).zone
                        .is_some_and(|z| ctx.hierarchy_contains(county_q, z)))
            }),
    );

    w.context.set_policy(
        VaccinatedInfectionPolicy,
        TransmissionModifier::for_model::<HybridModel>()
            .infectiousness_fn(|ctx, person, _| {
                let Some(infected_at) = ctx.infection_time(person) else {
                    return 1.0;
                };
                let age = ctx.get_current_time() - infected_at;
                if (1.0..3.0).contains(&age) {
                    0.5
                } else if (3.0..5.0).contains(&age) {
                    0.25
                } else {
                    1.0
                }
            })
            .when(|ctx, person| ctx.get_property::<Person, Vaccinated>(person).0),
    );

    let at_school_a = HybridPlace::Setting(Setting::School, w.school_a);
    let at_school_b = HybridPlace::Setting(Setting::School, w.school_b);
    let at_school_c = HybridPlace::Setting(Setting::School, w.school_c);
    let at_workplace_q = HybridPlace::Setting(Setting::Workplace, w.workplace_q);
    let at_home_teacher = HybridPlace::Setting(Setting::Home, w.home_teacher);

    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_school_a)
            - 0.5)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.supply_teacher, &at_school_b)
            - 0.2)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.supply_teacher, &at_school_c)
            - 0.4)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_school_a)
            - 0.6)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_workplace_q)
            - 0.6)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.supply_teacher, &(), &at_home_teacher)
            - 1.0)
            .abs()
            < 1e-12
    );

    let teacher = w.supply_teacher;
    let unvax = w.students_c[0];
    w.context.add_plan(10.0, move |ctx| {
        ctx.seed_infection(teacher);
        ctx.seed_infection(unvax);
    });
    w.context.add_plan(10.5, move |ctx| {
        assert!((ctx.infectiousness_multiplier_at(teacher, &at_home_teacher) - 1.0).abs() < 1e-12);
    });
    w.context.add_plan(11.5, move |ctx| {
        assert!((ctx.infectiousness_multiplier_at(teacher, &at_home_teacher) - 0.5).abs() < 1e-12);
        assert!((ctx.infectiousness_multiplier_at(unvax, &at_home_teacher) - 1.0).abs() < 1e-12);
    });
    w.context.add_plan(13.5, move |ctx| {
        assert!((ctx.infectiousness_multiplier_at(teacher, &at_home_teacher) - 0.25).abs() < 1e-12);
        assert!((ctx.infectiousness_multiplier_at(teacher, &at_school_c) - 0.1).abs() < 1e-12);
    });
    w.context.add_plan(15.5, move |ctx| {
        assert!((ctx.infectiousness_multiplier_at(teacher, &at_home_teacher) - 1.0).abs() < 1e-12);
    });
    w.context.execute();
}

#[test]
fn per_zone_non_copy_step_fn_inherits_across_dag_in_o1() {
    let mut w = build_world();

    w.context.node_data_mut(w.health_zone_k).mask_factor =
        Some(StepFn::new(0.8).step_at(10.0, 0.5));
    w.context.node_data_mut(w.district_m).mask_factor = Some(StepFn::new(0.25));

    let effective_zone_factor = |ctx: &Context, zone: ZoneId| {
        let now = ctx.get_current_time();
        ctx.ancestors(zone)
            .find_map(|z| ctx.node_data(z).mask_factor.as_ref().map(|s| s.at(now)))
            .unwrap_or(1.0)
    };

    assert!((effective_zone_factor(&w.context, w.school_a_zone) - 0.8).abs() < 1e-12);
    assert!((effective_zone_factor(&w.context, w.school_b_zone) - 0.25).abs() < 1e-12);

    let school_a_zone = w.school_a_zone;
    w.context.add_plan(15.0, move |ctx| {
        assert!((effective_zone_factor(ctx, school_a_zone) - 0.5).abs() < 1e-12);
    });
    w.context.execute();

    w.context.node_data_mut(w.school_a_zone).mask_factor = Some(StepFn::new(0.3));
    assert!((effective_zone_factor(&w.context, w.school_a_zone) - 0.3).abs() < 1e-12);
}

#[test]
fn hybrid_simulation_blocks_closed_schools_and_protects_teachers() {
    let mut w = build_world();

    w.context.set_setting_group_active(w.school_a, false);
    w.context.set_policy(
        DistrictPolicy,
        TransmissionModifier::new()
            .susceptibility(0.0)
            .when(|ctx, person| ctx.get_property::<Person, Role>(person) == Role::SupplyTeacher),
    );

    w.context.setup_transmission_loop();
    w.context.seed_infection(w.students_a[0]);
    w.context.seed_infection(w.students_b[0]);
    w.context.execute();

    let counts = w.context.get_data(TransmissionCountsPlugin);
    assert!(
        !counts.by_school.contains(&w.school_a),
        "closed school should have had zero transmissions"
    );
    assert!(counts.school > 0, "open school should have transmissions");
    assert!(
        counts.household > 0,
        "household network edges should still transmit"
    );
    assert_eq!(counts.teachers_infected, 0);
    assert!(w.context.infection_time(w.supply_teacher).is_none());
}

#[test]
fn per_person_bounds_stay_isolated_and_handles_only_clear_their_generation() {
    let mut w = build_world();
    let alice = w.students_a[0];
    let bob = w.students_a[1];

    let h1 = w.context.set_modifier(
        alice,
        Cough,
        TransmissionModifier::new().infectiousness(3.0),
    );
    assert_eq!(w.context.infectiousness_multiplier_bound(alice), 3.0);
    assert_eq!(w.context.infectiousness_multiplier_bound(bob), 1.0);

    let h2 = w.context.set_modifier(
        alice,
        Cough,
        TransmissionModifier::new().infectiousness(2.0),
    );
    w.context.clear_modifier(h1);
    assert_eq!(w.context.infectiousness_multiplier(alice), 2.0);

    w.context.clear_modifier(h2);
    assert_eq!(w.context.infectiousness_multiplier(alice), 1.0);
    assert_eq!(w.context.infectiousness_multiplier_bound(alice), 1.0);

    let p1 = w.context.set_policy(
        PersonalAntiviral,
        TransmissionModifier::new().infectiousness(0.5),
    );
    let p2 = w.context.set_policy(
        PersonalAntiviral,
        TransmissionModifier::new().infectiousness(0.25),
    );
    w.context.clear_policy(p1);
    assert_eq!(w.context.infectiousness_multiplier(alice), 0.25);
    w.context.clear_policy(p2);
    assert_eq!(w.context.infectiousness_multiplier(alice), 1.0);
}

#[test]
fn zero_base_susceptibility_skips_policy_evaluation() {
    use std::cell::Cell;
    use std::rc::Rc;

    let mut w = build_world();
    let alice = w.students_a[0];
    let calls = Rc::new(Cell::new(0usize));
    let calls_ref = Rc::clone(&calls);

    w.context.set_policy(
        DistrictPolicy,
        TransmissionModifier::new().susceptibility_fn(move |_, _, _, _| {
            calls_ref.set(calls_ref.get() + 1);
            0.5
        }),
    );

    assert_eq!(w.context.susceptibility(alice, None, &()), 0.5);
    assert_eq!(calls.get(), 1);

    w.context.seed_infection(alice);
    assert_eq!(w.context.susceptibility(alice, None, &()), 0.0);
    assert_eq!(calls.get(), 1);
}

#[test]
fn modifier_groups_resolve_overlapping_regions_by_priority_min_or_custom_rule() {
    let mut w = build_world();

    let county_q = w.county_q;
    let health_zone_k = w.health_zone_k;
    let in_zone = |ctx: &Context, place: &HybridPlace, target: ZoneId| {
        matches!(place, HybridPlace::Setting(_, g)
            if ctx.setting_group_data(*g).zone
                .is_some_and(|z| ctx.hierarchy_contains(target, z)))
    };

    w.context.set_policy(
        CountyMask,
        TransmissionModifier::new()
            .group(Masking)
            .priority(1)
            .infectiousness(0.6)
            .when_place(move |ctx, _, place| in_zone(ctx, place, county_q)),
    );
    w.context.set_policy(
        HealthDistrictMask,
        TransmissionModifier::new()
            .group(Masking)
            .priority(2)
            .infectiousness(0.4)
            .when_place(move |ctx, _, place| in_zone(ctx, place, health_zone_k)),
    );
    w.context.set_modifier(
        w.student,
        PersonalAntiviral,
        TransmissionModifier::new().infectiousness(0.5),
    );

    let at_school_a = HybridPlace::Setting(Setting::School, w.school_a);
    let at_school_b = HybridPlace::Setting(Setting::School, w.school_b);
    let at_workplace_q = HybridPlace::Setting(Setting::Workplace, w.workplace_q);

    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_school_a)
            - 0.2)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_workplace_q)
            - 0.3)
            .abs()
            < 1e-12
    );

    w.context.set_policy(
        CountyExemption,
        TransmissionModifier::new()
            .group(Masking)
            .priority(3)
            .infectiousness(1.0)
            .when_place(move |ctx, _, place| in_zone(ctx, place, county_q)),
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_school_a)
            - 0.5)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.supply_teacher, &at_school_b)
            - 0.4)
            .abs()
            < 1e-12
    );

    w.context.set_policy(
        CountyVentilation,
        TransmissionModifier::new()
            .group(StrictVentilation)
            .susceptibility(0.7)
            .when_place(move |ctx, _, place| in_zone(ctx, place, county_q)),
    );
    w.context.set_policy(
        HealthDistrictVentilation,
        TransmissionModifier::new()
            .group(StrictVentilation)
            .susceptibility(0.5)
            .when_place(move |ctx, _, place| in_zone(ctx, place, health_zone_k)),
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_school_a)
            - 0.5)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_workplace_q)
            - 0.7)
            .abs()
            < 1e-12
    );

    w.context.set_policy(
        CountyVentilation,
        TransmissionModifier::new()
            .group(CancelOnOverlap)
            .susceptibility(0.7)
            .when_place(move |ctx, _, place| in_zone(ctx, place, county_q)),
    );
    w.context.set_policy(
        HealthDistrictVentilation,
        TransmissionModifier::new()
            .group(CancelOnOverlap)
            .susceptibility(0.5)
            .when_place(move |ctx, _, place| in_zone(ctx, place, health_zone_k)),
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_school_a)
            - 1.0)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .susceptibility_multiplier_at(w.student, &(), &at_workplace_q)
            - 0.7)
            .abs()
            < 1e-12
    );
}

#[test]
fn for_model_modifier_infers_place_without_annotations() {
    let mut w = build_world();
    let school_a = w.school_a;

    // Built outside set_policy with no explicit closure parameter types.
    let modifier = TransmissionModifier::for_model::<HybridModel>()
        .infectiousness(0.3)
        .when_place(move |_ctx, _person, place| {
            matches!(place, HybridPlace::Setting(Setting::School, g) if *g == school_a)
        });

    w.context.set_policy(DistrictPolicy, modifier);

    let at_school_a = HybridPlace::Setting(Setting::School, w.school_a);
    let at_school_b = HybridPlace::Setting(Setting::School, w.school_b);
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_school_a)
            - 0.3)
            .abs()
            < 1e-12
    );
    assert!(
        (w.context
            .infectiousness_multiplier_at(w.student, &at_school_b)
            - 1.0)
            .abs()
            < 1e-12
    );
}
