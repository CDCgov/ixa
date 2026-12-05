//! Interventions by geography, as modifiers on the people who follow them:
//!
//! - a mask mandate for the residents of two counties, with fixed dates,
//!   outside the household only;
//! - masks in every school located in the third county, whoever attends;
//! - a statewide stay-home advisory that starts at a case count.
use ixa::core_epi::prelude::*;
use ixa::prelude::*;

use crate::population::{Person, PersonId, Region, Setting};

define_modifier!(MaskMandate);
define_modifier!(SchoolMasks);
define_modifier!(StayHomeAdvisory);

// Whether a person follows each intervention when it applies to them, drawn
// once, so starting one needs no pass over the people it covers.
define_property!(struct WearsMask(pub bool), Person, default_const = WearsMask(false));
define_property!(struct StaysHome(pub bool), Person, default_const = StaysHome(false));

define_rng!(ComplianceRng);

const MASK_ACCEPTANCE: f64 = 0.7;
const MASK_START: f64 = 10.0;
const MASK_RELAXED: f64 = 40.0;
const MASK_END: f64 = 70.0;

const ADVISORY_ACCEPTANCE: f64 = 0.5;
const ADVISORY_CASES: usize = 50;
const ADVISORY_DURATION: f64 = 30.0;

#[derive(Default)]
struct Cases {
    /// By the county's position among the counties.
    by_county: Vec<usize>,
    /// Whether the run has interventions at all.
    interventions: bool,
    advisory_started: bool,
}
define_data_plugin!(CasesPlugin, Cases, Cases::default());

pub fn setup(context: &mut Context) {
    context.get_data_mut(CasesPlugin).interventions = true;
    let people: Vec<PersonId> = context.get_entity_iterator::<Person>().collect();
    for person in people {
        let wears_mask = context.sample_bool(ComplianceRng, MASK_ACCEPTANCE);
        context.set_property(person, WearsMask(wears_mask));
        let stays_home = context.sample_bool(ComplianceRng, ADVISORY_ACCEPTANCE);
        context.set_property(person, StaysHome(stays_home));
    }
    let counties = context.regions_at(Region::County).to_vec();

    // The mandate's dates are known, so its whole course is one step
    // function: nothing switches it on or off later.
    context.set_modifier_for(
        with!(Person, WearsMask(true)),
        MaskMandate,
        TransmissionModifier::new()
            .infectiousness(
                StepFn::new(1.0)
                    .step_at(MASK_START, 0.4)
                    .step_at(MASK_RELAXED, 0.7)
                    .step_at(MASK_END, 1.0),
            )
            .susceptibility(
                StepFn::new(1.0)
                    .step_at(MASK_START, 0.6)
                    .step_at(MASK_RELAXED, 0.8)
                    .step_at(MASK_END, 1.0),
            )
            .for_residents_of([counties[0], counties[1]])
            .in_settings([Setting::School, Setting::Workplace, Setting::Community]),
    );

    // By where the school is, not where its pupils live.
    context.set_modifier_for(
        with!(Person),
        SchoolMasks,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.7)
            .in_settings([Setting::School])
            .in_regions([counties[2]]),
    );
}

/// Count a case, starting the advisory when the state reaches the threshold.
pub fn record_case(context: &mut Context, person: PersonId) {
    let county = context.region_of(person, Region::County).unwrap();
    let position = context.region_position(county);
    let county_count = context.regions_at(Region::County).len();
    let cases = context.get_data_mut(CasesPlugin);
    cases.by_county.resize(county_count, 0);
    cases.by_county[position] += 1;
    let total: usize = cases.by_county.iter().sum();
    if !cases.interventions || cases.advisory_started || total < ADVISORY_CASES {
        return;
    }
    cases.advisory_started = true;

    // The start is not known ahead, so the modifier is set here and cleared
    // by a plan. The state covers everyone living in its counties.
    let state = context.regions_at(Region::State)[0];
    let followers = with!(Person, StaysHome(true));
    context.set_modifier_for(
        followers,
        StayHomeAdvisory,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .susceptibility(0.5)
            .for_residents_of([state]),
    );
    println!(
        "day {:.1}: statewide stay-home advisory starts",
        context.get_current_time()
    );
    let end = context.get_current_time() + ADVISORY_DURATION;
    context.add_plan(end, move |context| {
        context.clear_modifier(StayHomeAdvisory);
    });
}

/// Cases by the name of the county the person lives in.
pub fn cases_by_county(context: &Context) -> Vec<(String, usize)> {
    let cases = &context.get_data(CasesPlugin).by_county;
    let mut by_county = Vec::new();
    for &county in context.regions_at(Region::County) {
        let name = context.region_name(county).to_string();
        let position = context.region_position(county);
        by_county.push((name, cases.get(position).copied().unwrap_or(0)));
    }
    by_county
}
