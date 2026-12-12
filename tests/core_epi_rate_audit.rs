//! Empirical statistical verification of NHPP transmission rates across:
//! - Hybrid settings + household network thinning
//! - Weighted many-to-many settings (fixed vs. changing loop paths)
//! - O(1) school closures and reopenings mid-infection without reforecast
//! - Overlapping `define_modifier_group!` priority rules, infection-age gating
//!   via `ctx.infection_time(...)`, and infectiousness bounds dropping mid-infection

use ixa::core_epi::prelude::*;
use ixa::prelude::*;

define_entity!(Person);
define_hierarchy!(pub Zone);

#[derive(Default)]
pub struct PlaceData {
    zone: Option<ZoneId>,
}

define_settings!(pub Setting for Person {
    Home = "home",
    School = "school",
}, data = PlaceData);

define_network!(HouseholdNet, Person, layers = { Household }, data = ZoneId);

define_property!(
    struct Vaccinated(bool),
    Person,
    default_const = Vaccinated(false)
);

define_modifier_group!(Masking, Combine::HighestPriority);
define_modifier!(MarionCountyMask);
define_modifier!(CentralHealthMask);
define_modifier!(VaccinatedInfectionPolicy);
define_modifier!(Cough);

define_rng!(HybridRng);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HybridPlace {
    Household(ZoneId),
    Setting(Setting, SettingGroupId<Setting>),
}

#[derive(Default)]
struct PlaceAttemptCounts {
    household: usize,
    home: usize,
    oakridge: usize,
    maple: usize,
}

define_data_plugin!(
    PlaceAttemptCountsPlugin,
    PlaceAttemptCounts,
    PlaceAttemptCounts::default()
);

#[derive(Clone, Copy)]
struct AuditGroups {
    home: SettingGroupId<Setting>,
    oakridge: SettingGroupId<Setting>,
    maple: SettingGroupId<Setting>,
}

define_data_plugin!(AuditGroupsPlugin, Option<AuditGroups>, None);

struct RateAuditHybrid;
struct RateAuditFixedSettings;
struct RateAuditChangingSettings;

fn record_attempt(context: &mut Context, place: Option<HybridPlace>) {
    let groups = context.get_data(AuditGroupsPlugin).unwrap();
    let counts = context.get_data_mut(PlaceAttemptCountsPlugin);
    match place {
        Some(HybridPlace::Household(_)) => counts.household += 1,
        Some(HybridPlace::Setting(_, g)) if g == groups.home => counts.home += 1,
        Some(HybridPlace::Setting(_, g)) if g == groups.oakridge => counts.oakridge += 1,
        Some(HybridPlace::Setting(_, g)) if g == groups.maple => counts.maple += 1,
        _ => {}
    }
}

impl InfectionManager<RateAuditHybrid> for Context {
    type Entity = Person;
    type Details = ();
    type Place = HybridPlace;

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(10.0, 50.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        if infector.is_some() && Some(person) != infector {
            1.0
        } else {
            0.0
        }
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<HybridPlace>,
    ) {
        if infector.is_some() {
            record_attempt(self, place);
            InfectionManager::<RateAuditHybrid>::set_infectiousness_rate_fn(
                self,
                infectee,
                ConstantRateFn::new(0.0, 0.0),
                (),
            );
        }
    }
}

impl TransmissionManager<RateAuditHybrid> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        let household_rate = self.get_degree(HouseholdNet::Household, person) as f64;
        household_rate + self.max_setting_multiplier::<Setting>(person)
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
        let base_rate = InfectionManager::<RateAuditHybrid>::infectiousness_rate(self, person)?;
        if self.sample_bool(HybridRng, household_rate / max_total) {
            if !TransmissionManager::<RateAuditHybrid>::accept_proposal(
                self,
                person,
                base_rate * max_total,
                forecast,
            ) {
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
            if !TransmissionManager::<RateAuditHybrid>::accept_proposal(
                self, person, total, forecast,
            ) {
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

impl InfectionManager<RateAuditFixedSettings> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (Setting, SettingGroupId<Setting>);

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(10.0, 100.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        if infector.is_some() && Some(person) != infector {
            1.0
        } else {
            0.0
        }
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<(Setting, SettingGroupId<Setting>)>,
    ) {
        if infector.is_some() {
            record_attempt(self, place.map(|(s, g)| HybridPlace::Setting(s, g)));
            InfectionManager::<RateAuditFixedSettings>::set_infectiousness_rate_fn(
                self,
                infectee,
                ConstantRateFn::new(0.0, 0.0),
                (),
            );
        }
    }
}

impl TransmissionManager<RateAuditFixedSettings> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        self.current_setting_multiplier::<Setting>(person)
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (Setting, SettingGroupId<Setting>)>> {
        TransmissionManager::<RateAuditFixedSettings>::sample_setting_attempt::<Setting>(
            self, person,
        )
    }
}

impl InfectionManager<RateAuditChangingSettings> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (Setting, SettingGroupId<Setting>);

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(10.0, 100.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        if infector.is_some() && Some(person) != infector {
            1.0
        } else {
            0.0
        }
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<(Setting, SettingGroupId<Setting>)>,
    ) {
        if infector.is_some() {
            record_attempt(self, place.map(|(s, g)| HybridPlace::Setting(s, g)));
            InfectionManager::<RateAuditChangingSettings>::set_infectiousness_rate_fn(
                self,
                infectee,
                ConstantRateFn::new(0.0, 0.0),
                (),
            );
        }
    }
}

impl TransmissionManager<RateAuditChangingSettings> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<Setting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), (Setting, SettingGroupId<Setting>)>> {
        TransmissionManager::<RateAuditChangingSettings>::evaluate_setting_forecast::<Setting>(
            self, person, forecast,
        )
    }
}

fn assert_poisson_close(label: &str, observed: usize, expected: f64) {
    let z = (observed as f64 - expected).abs() / expected.sqrt();
    assert!(
        z < 4.0,
        "{label}: observed {observed}, expected {expected:.1} (z = {z:.2})"
    );
}

#[test]
fn hybrid_nhpp_rates_match_exact_household_and_weighted_setting_integrals() {
    let mut context = Context::new();
    context.init_random(12345);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 1.0);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.5),
        (Setting::School, 0.5),
    ]));

    let marion_county = context.add_node(Zone, None, ());
    let central_health = context.add_node(Zone, None, ());
    let riverview_district = context.add_node(Zone, [marion_county, central_health], ());

    let home = context.create_setting_group(Setting::Home, PlaceData::default());
    let oakridge = context.create_setting_group(
        Setting::School,
        PlaceData {
            zone: Some(riverview_district),
        },
    );
    let maple = context.create_setting_group(Setting::School, PlaceData::default());

    let teacher = context.add_entity(with!(Person, Vaccinated(true))).unwrap();
    let others: Vec<PersonId> = (0..10)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();

    // Household network: degree H = 3.
    for &neighbor in &others[..3] {
        context
            .add_edge_bidi(HouseholdNet::Household, teacher, neighbor, marion_county)
            .unwrap();
    }
    // Settings: Home (M=1), Oakridge (weight 3 -> share 0.3, M=2), Maple (weight 2 -> share 0.2, M=4).
    context.add_setting_member(home, teacher);
    context.add_setting_member(home, others[0]);
    context.add_setting_member_weighted(oakridge, teacher, 3.0);
    for &p in &others[1..3] {
        context.add_setting_member(oakridge, p);
    }
    context.add_setting_member_weighted(maple, teacher, 2.0);
    for &p in &others[3..7] {
        context.add_setting_member(maple, p);
    }

    *context.get_data_mut(AuditGroupsPlugin) = Some(AuditGroups {
        home,
        oakridge,
        maple,
    });

    // Overlapping Masking group on Oakridge: CentralHealthMask (priority 2, 0.5)
    // overrides MarionCountyMask (priority 1, 0.6).
    let in_zone = |ctx: &Context, place: &HybridPlace, target: ZoneId| {
        matches!(place, HybridPlace::Setting(_, g)
            if ctx.setting_group_data(*g).zone
                .is_some_and(|z| ctx.hierarchy_contains(target, z)))
    };
    InfectionManager::<RateAuditHybrid>::set_policy(
        &mut context,
        MarionCountyMask,
        TransmissionModifier::new()
            .group(Masking)
            .priority(1)
            .infectiousness(0.6)
            .when_place(move |ctx, _, place| in_zone(ctx, place, marion_county)),
    );
    InfectionManager::<RateAuditHybrid>::set_policy(
        &mut context,
        CentralHealthMask,
        TransmissionModifier::new()
            .group(Masking)
            .priority(2)
            .infectiousness(0.5)
            .when_place(move |ctx, _, place| in_zone(ctx, place, central_health)),
    );

    // Infection-age dynamic factor: [10, 20) -> 0.5, [20, 30) -> 0.25, else 1.0.
    InfectionManager::<RateAuditHybrid>::set_policy(
        &mut context,
        VaccinatedInfectionPolicy,
        TransmissionModifier::new()
            .infectiousness_fn(|ctx, person, _| {
                let Some(infected_at) =
                    InfectionManager::<RateAuditHybrid>::infection_time(ctx, person)
                else {
                    return 1.0;
                };
                let age = ctx.get_current_time() - infected_at;
                if (10.0..20.0).contains(&age) {
                    0.5
                } else if (20.0..30.0).contains(&age) {
                    0.25
                } else {
                    1.0
                }
            })
            .when(|ctx, person| ctx.get_property::<Person, Vaccinated>(person).0),
    );

    // Per-person bound > 1.0 during [0, 10), then cleared mid-infection (testing bound drop).
    let cough = InfectionManager::<RateAuditHybrid>::set_modifier(
        &mut context,
        teacher,
        Cough,
        TransmissionModifier::new().infectiousness(2.0),
    );
    context.add_plan(10.0, move |ctx| {
        InfectionManager::<RateAuditHybrid>::clear_modifier(ctx, cough);
    });

    TransmissionManager::<RateAuditHybrid>::setup_transmission_loop(&mut context);
    TransmissionManager::<RateAuditHybrid>::seed_infection(&mut context, teacher);
    context.execute();

    // Base integral: [0,10)*20 + [10,20)*5 + [20,30)*2.5 + [30,50)*10 = 475.0.
    let counts = context.get_data(PlaceAttemptCountsPlugin);
    assert_poisson_close("hybrid household", counts.household, 475.0 * 3.0);
    assert_poisson_close("hybrid home", counts.home, 475.0 * 0.5 * 1.0);
    assert_poisson_close("hybrid oakridge", counts.oakridge, 475.0 * 0.3 * 2.0 * 0.5);
    assert_poisson_close("hybrid maple", counts.maple, 475.0 * 0.2 * 4.0);
}

fn setup_weighted_context(
    seed: u64,
) -> (
    Context,
    PersonId,
    SettingGroupId<Setting>,
    SettingGroupId<Setting>,
) {
    let mut context = Context::new();
    context.init_random(seed);
    context.set_setting_alpha(Setting::Home, 1.0);
    context.set_setting_alpha(Setting::School, 1.0);
    context.set_itinerary_assignment(Itinerary::new([
        (Setting::Home, 0.5),
        (Setting::School, 0.5),
    ]));
    let home = context.create_setting_group(Setting::Home, PlaceData::default());
    let oakridge = context.create_setting_group(Setting::School, PlaceData::default());
    let maple = context.create_setting_group(Setting::School, PlaceData::default());
    let teacher = context.add_entity(Person).unwrap();
    let others: Vec<PersonId> = (0..7)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();

    context.add_setting_member(home, teacher);
    context.add_setting_member(home, others[0]); // M_home = 1
    context.add_setting_member_weighted(oakridge, teacher, 3.0);
    for &p in &others[1..3] {
        context.add_setting_member(oakridge, p); // M_oakridge = 2
    }
    context.add_setting_member_weighted(maple, teacher, 2.0);
    for &p in &others[3..7] {
        context.add_setting_member(maple, p); // M_maple = 4
    }
    *context.get_data_mut(AuditGroupsPlugin) = Some(AuditGroups {
        home,
        oakridge,
        maple,
    });
    (context, teacher, oakridge, maple)
}

#[test]
fn fixed_and_changing_weighted_settings_loops_produce_exact_rates() {
    // Path A: fixed settings (current_setting_multiplier + sample_setting_attempt).
    let (mut fixed_ctx, fixed_teacher, _, _) = setup_weighted_context(101);
    TransmissionManager::<RateAuditFixedSettings>::setup_transmission_loop(&mut fixed_ctx);
    TransmissionManager::<RateAuditFixedSettings>::seed_infection(&mut fixed_ctx, fixed_teacher);
    fixed_ctx.execute();
    let fixed_counts = fixed_ctx.get_data(PlaceAttemptCountsPlugin);
    // Base integral = 10.0 * 100.0 = 1000.0.
    assert_poisson_close("fixed home", fixed_counts.home, 1000.0 * 0.5 * 1.0);
    assert_poisson_close("fixed oakridge", fixed_counts.oakridge, 1000.0 * 0.3 * 2.0);
    assert_poisson_close("fixed maple", fixed_counts.maple, 1000.0 * 0.2 * 4.0);

    // Path B: changing settings (max_setting_multiplier + evaluate_setting_forecast).
    let (mut changing_ctx, changing_teacher, _, _) = setup_weighted_context(202);
    TransmissionManager::<RateAuditChangingSettings>::setup_transmission_loop(&mut changing_ctx);
    TransmissionManager::<RateAuditChangingSettings>::seed_infection(
        &mut changing_ctx,
        changing_teacher,
    );
    changing_ctx.execute();
    let changing_counts = changing_ctx.get_data(PlaceAttemptCountsPlugin);
    assert_poisson_close("changing home", changing_counts.home, 1000.0 * 0.5 * 1.0);
    assert_poisson_close(
        "changing oakridge",
        changing_counts.oakridge,
        1000.0 * 0.3 * 2.0,
    );
    assert_poisson_close("changing maple", changing_counts.maple, 1000.0 * 0.2 * 4.0);
}

#[test]
fn closing_and_reopening_schools_mid_infection_matches_exact_nhpp_integral() {
    let (mut context, teacher, oakridge, maple) = setup_weighted_context(303);

    // Schedule O(1) school closures and reopenings mid-infection with NO reforecast:
    // [0, 25):   both open (0.5 Home, 0.3 Oakridge, 0.2 Maple)
    // [25, 50):  Oakridge closed (0.5 Home, 0.5 Maple)
    // [50, 75):  both closed (1.0 Home)
    // [75, 100): both reopened (0.5 Home, 0.3 Oakridge, 0.2 Maple)
    context.add_plan(25.0, move |ctx| {
        ctx.set_setting_group_active(oakridge, false);
    });
    context.add_plan(50.0, move |ctx| {
        ctx.set_setting_group_active(maple, false);
    });
    context.add_plan(75.0, move |ctx| {
        ctx.set_setting_group_active(oakridge, true);
        ctx.set_setting_group_active(maple, true);
    });

    TransmissionManager::<RateAuditChangingSettings>::setup_transmission_loop(&mut context);
    TransmissionManager::<RateAuditChangingSettings>::seed_infection(&mut context, teacher);
    context.execute();

    let counts = context.get_data(PlaceAttemptCountsPlugin);
    assert_poisson_close("closure home", counts.home, 625.0);
    assert_poisson_close("closure oakridge", counts.oakridge, 300.0);
    assert_poisson_close("closure maple", counts.maple, 900.0);
}

define_settings!(pub SymmetrySetting for Person {
    Home = "home",
    School = "school",
    Community = "community",
});

#[derive(Default)]
struct PairwiseCounts {
    by_pair_and_kind: ixa::HashMap<(PersonId, PersonId, SymmetrySetting), usize>,
}

define_data_plugin!(
    PairwiseCountsPlugin,
    PairwiseCounts,
    PairwiseCounts::default()
);

struct SymmetryFixedModel;
struct SymmetryChangingModel;

fn record_pairwise(
    context: &mut Context,
    infector: Option<PersonId>,
    infectee: PersonId,
    place: Option<(SymmetrySetting, SettingGroupId<SymmetrySetting>)>,
) {
    if let (Some(from), Some((kind, _))) = (infector, place) {
        *context
            .get_data_mut(PairwiseCountsPlugin)
            .by_pair_and_kind
            .entry((from, infectee, kind))
            .or_insert(0) += 1;
    }
}

impl InfectionManager<SymmetryFixedModel> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (SymmetrySetting, SettingGroupId<SymmetrySetting>);

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(10.0, 200.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        let is_seeded = InfectionManager::<SymmetryFixedModel>::infectiousness_rate(self, person)
            .is_some_and(|rate| rate > 0.0);
        if infector.is_some() && !is_seeded {
            1.0
        } else {
            0.0
        }
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<Self::Place>,
    ) {
        if infector.is_some() {
            record_pairwise(self, infector, infectee, place);
            InfectionManager::<SymmetryFixedModel>::set_infectiousness_rate_fn(
                self,
                infectee,
                ConstantRateFn::new(0.0, 0.0),
                (),
            );
        }
    }
}

impl TransmissionManager<SymmetryFixedModel> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        self.current_setting_multiplier::<SymmetrySetting>(person)
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (SymmetrySetting, SettingGroupId<SymmetrySetting>)>>
    {
        TransmissionManager::<SymmetryFixedModel>::sample_setting_attempt::<SymmetrySetting>(
            self, person,
        )
    }
}

impl InfectionManager<SymmetryChangingModel> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (SymmetrySetting, SettingGroupId<SymmetrySetting>);

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(10.0, 200.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        let is_seeded =
            InfectionManager::<SymmetryChangingModel>::infectiousness_rate(self, person)
                .is_some_and(|rate| rate > 0.0);
        if infector.is_some() && !is_seeded {
            1.0
        } else {
            0.0
        }
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<Self::Place>,
    ) {
        if infector.is_some() {
            record_pairwise(self, infector, infectee, place);
            InfectionManager::<SymmetryChangingModel>::set_infectiousness_rate_fn(
                self,
                infectee,
                ConstantRateFn::new(0.0, 0.0),
                (),
            );
        }
    }
}

impl TransmissionManager<SymmetryChangingModel> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<SymmetrySetting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), (SymmetrySetting, SettingGroupId<SymmetrySetting>)>>
    {
        TransmissionManager::<SymmetryChangingModel>::evaluate_setting_forecast::<SymmetrySetting>(
            self, person, forecast,
        )
    }
}

#[test]
fn empirical_pairwise_contact_symmetry_for_asymmetric_itineraries() {
    // Alice: 0.8 Home / 0.2 Community; Bob: 0.2 Home / 0.8 Community; Carol: 0.5 / 0.5.
    // Home (alpha = 1.0, P = 1.5):      c(Alice <-> Bob) = 2000 * 0.8 * 0.2 * 1.0 = 320.0.
    // Community (alpha = 0.0, P = 1.5): c(Alice <-> Bob) = 2000 * 0.2 * 0.8 / 1.5 = 213.33.
    let expected_home = 2000.0 * 0.8 * 0.2;
    let expected_comm = 2000.0 * 0.2 * 0.8 / 1.5;

    for (use_changing, seed_base) in [(false, 1000_u64), (true, 2000_u64)] {
        let run = |seed_bob: bool, seed: u64| -> (usize, usize) {
            let mut context = Context::new();
            context.init_random(seed);
            context.set_setting_alpha(SymmetrySetting::Home, 1.0);
            context.set_setting_alpha(SymmetrySetting::School, 0.5);
            context.set_setting_alpha(SymmetrySetting::Community, 0.0);

            let home = context.create_setting_group(SymmetrySetting::Home, ());
            context.create_population_setting_group(SymmetrySetting::Community, ());

            let alice = context.add_entity(Person).unwrap();
            let bob = context.add_entity(Person).unwrap();
            let carol = context.add_entity(Person).unwrap();
            for p in [alice, bob, carol] {
                context.add_setting_member(home, p);
            }
            context.set_itinerary_assignment(Itinerary::new([
                (SymmetrySetting::Home, 0.5),
                (SymmetrySetting::Community, 0.5),
            ]));
            define_modifier!(CustomSchedule);
            context.set_itinerary_modifier(
                alice,
                CustomSchedule,
                ItineraryModifier::new().replace(Itinerary::new([
                    (SymmetrySetting::Home, 0.8),
                    (SymmetrySetting::Community, 0.2),
                ])),
            );
            context.set_itinerary_modifier(
                bob,
                CustomSchedule,
                ItineraryModifier::new().replace(Itinerary::new([
                    (SymmetrySetting::Home, 0.2),
                    (SymmetrySetting::Community, 0.8),
                ])),
            );

            let (source, target) = if seed_bob { (bob, alice) } else { (alice, bob) };
            if use_changing {
                TransmissionManager::<SymmetryChangingModel>::setup_transmission_loop(&mut context);
                TransmissionManager::<SymmetryChangingModel>::seed_infection(&mut context, source);
            } else {
                TransmissionManager::<SymmetryFixedModel>::setup_transmission_loop(&mut context);
                TransmissionManager::<SymmetryFixedModel>::seed_infection(&mut context, source);
            }
            context.execute();

            let map = &context.get_data(PairwiseCountsPlugin).by_pair_and_kind;
            let h = *map
                .get(&(source, target, SymmetrySetting::Home))
                .unwrap_or(&0);
            let c = *map
                .get(&(source, target, SymmetrySetting::Community))
                .unwrap_or(&0);
            (h, c)
        };

        let (ab_home, ab_comm) = run(false, seed_base + 1);
        let (ba_home, ba_comm) = run(true, seed_base + 2);
        let label = if use_changing { "changing" } else { "fixed" };
        assert_poisson_close(&format!("{label} Alice->Bob Home"), ab_home, expected_home);
        assert_poisson_close(&format!("{label} Bob->Alice Home"), ba_home, expected_home);
        assert_poisson_close(
            &format!("{label} Alice->Bob Community"),
            ab_comm,
            expected_comm,
        );
        assert_poisson_close(
            &format!("{label} Bob->Alice Community"),
            ba_comm,
            expected_comm,
        );
    }
}

#[test]
fn supply_teacher_across_five_schools_satisfies_detailed_balance() {
    // 5 identical schools (alpha = 0.5), each with 20 full-time staff (0.5 Home / 0.5 School).
    // Supply teacher splits 0.5 School equally across all 5 schools (0.1 per school).
    // Every school has P_g = 20 * 0.5 + 0.1 = 10.1.
    // Outgoing school rate from supply teacher to all 100 colleagues:
    //   5 * 2000 * 0.1 * (10.1 - 0.1) * 10.1^(-0.5) = 10000 / sqrt(10.1) ~= 3146.58.
    // Incoming school rate from one colleague (0.5 share) to supply teacher (0.1 share):
    //   2000 * 0.5 * 0.1 * 10.1^(-0.5) = 100 / sqrt(10.1) ~= 31.47 per colleague,
    //   summed across 100 colleagues = 10000 / sqrt(10.1) (exact detailed balance!).
    let expected_total = 10_000.0 / 10.1_f64.sqrt();

    let build = |seed: u64| {
        let mut context = Context::new();
        context.init_random(seed);
        context.set_setting_alpha(SymmetrySetting::Home, 1.0);
        context.set_setting_alpha(SymmetrySetting::School, 0.5);
        context.set_setting_alpha(SymmetrySetting::Community, 0.0);
        context.set_itinerary_assignment(Itinerary::new([
            (SymmetrySetting::Home, 0.5),
            (SymmetrySetting::School, 0.5),
        ]));

        let supply = context.add_entity(Person).unwrap();
        let supply_home = context.create_setting_group(SymmetrySetting::Home, ());
        context.add_setting_member(supply_home, supply);

        let mut colleagues = Vec::new();
        for _ in 0..5 {
            let school = context.create_setting_group(SymmetrySetting::School, ());
            context.add_setting_member(school, supply);
            for _ in 0..20 {
                let p = context.add_entity(Person).unwrap();
                let h = context.create_setting_group(SymmetrySetting::Home, ());
                context.add_setting_member(h, p);
                context.add_setting_member(school, p);
                colleagues.push(p);
            }
        }
        (context, supply, colleagues)
    };

    // 1. Outgoing attempts from supply teacher across all 5 schools (changing loop).
    let (mut out_ctx, supply, _) = build(501);
    TransmissionManager::<SymmetryChangingModel>::setup_transmission_loop(&mut out_ctx);
    TransmissionManager::<SymmetryChangingModel>::seed_infection(&mut out_ctx, supply);
    out_ctx.execute();
    let outgoing: usize = out_ctx
        .get_data(PairwiseCountsPlugin)
        .by_pair_and_kind
        .iter()
        .filter(|&(&(from, _, kind), _)| from == supply && kind == SymmetrySetting::School)
        .map(|(_, &c)| c)
        .sum();
    assert_poisson_close("supply teacher outgoing", outgoing, expected_total);

    // 2. Incoming attempts to supply teacher when all 100 colleagues are infected.
    // Each colleague is seeded simultaneously; base_susceptibility allows repeat attempts
    // to supply teacher (whose rate fn is zeroed on infection so supply doesn't transmit back).
    let (mut in_ctx, supply_in, colleagues) = build(502);
    TransmissionManager::<SymmetryChangingModel>::setup_transmission_loop(&mut in_ctx);
    for colleague in colleagues {
        TransmissionManager::<SymmetryChangingModel>::seed_infection(&mut in_ctx, colleague);
    }
    in_ctx.execute();
    let incoming: usize = in_ctx
        .get_data(PairwiseCountsPlugin)
        .by_pair_and_kind
        .iter()
        .filter(|&(&(_, to, kind), _)| to == supply_in && kind == SymmetrySetting::School)
        .map(|(_, &c)| c)
        .sum();
    assert_poisson_close("supply teacher incoming", incoming, expected_total);
}
