#![cfg(feature = "core_epi")]

use std::cell::Cell;

use ixa::core_epi::{
    ConstantRateFn, ContactAttempt, EmpiricalRateFn, InfectionManager, InvertibleRate, Itinerary,
    ModifiersExt, PastInfection, RateAssignment, SettingGroupId, SettingKind, SettingsExt, StepFn,
    TransmissibilityExt, TransmissionManager, TransmissionModifier, MAX_SETTINGS,
};
use ixa::define_modifier;
use ixa::prelude::*;

define_entity!(Person);

struct Sir;

const POPULATION: usize = 1000;

impl InfectionManager<Sir> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        RateAssignment::Library(0)
    }
}

// Homogeneous mixing: all defaults.
impl TransmissionManager<Sir> for Context {}

/// A context with `people` people and `Sir`'s library holding one constant
/// rate function.
fn sir_context(seed: u64, people: usize, rate: f64, duration: f64) -> (Context, Vec<PersonId>) {
    let mut context = Context::new();
    context.init_random(seed);
    let people = (0..people)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();
    InfectionManager::<Sir>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(rate, duration).into()],
    );
    (context, people)
}

fn sir_infected_count(context: &Context) -> usize {
    context
        .get_entity_iterator::<Person>()
        .filter(|&p| InfectionManager::<Sir>::infection_time(context, p).is_some())
        .count()
}

fn effective_infectiousness<M: 'static>(
    context: &Context,
    person: EntityId<<Context as InfectionManager<M>>::Entity>,
) -> Option<f64>
where
    Context: InfectionManager<M>,
{
    InfectionManager::<M>::infectiousness_rate(context, person)
        .map(|rate| rate * TransmissibilityExt::<M>::infectiousness_multiplier(context, person))
}

/// Final size of an outbreak seeded with five infections.
fn run(r0: f64) -> usize {
    let (mut context, _) = sir_context(42, POPULATION, r0 / 5.0, 5.0);
    TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
    TransmissionManager::<Sir>::seed_infections(&mut context, Person, 5);
    context.execute();
    sir_infected_count(&context)
}

const RUNS: u64 = 50;

/// Mean of `attempts(seed)` over `RUNS` seeds.
fn mean_attempts(attempts: impl Fn(u64) -> usize) -> f64 {
    let mut total = 0;
    for seed in 0..RUNS {
        total += attempts(seed);
    }
    total as f64 / RUNS as f64
}

fn assert_about(mean: f64, expected: f64, tolerance: f64) {
    assert!(
        (mean - expected).abs() < tolerance,
        "expected about {expected} attempts per run, got {mean}"
    );
}

#[test]
fn outbreak_spreads_and_ends() {
    // Final size for R0 = 2 is ~80%; `execute` returning means every loop ended.
    let infected = run(2.0);
    assert!(
        (700..=900).contains(&infected),
        "unexpected final size {infected}"
    );
}

#[test]
fn susceptibility_modifiers_compose_and_persist_across_infection() {
    define_modifier!(Vaccine);
    define_modifier!(Age);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, person, None, &()),
        1.0
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new().susceptibility(0.5),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Age,
        TransmissionModifier::new().susceptibility(0.5),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, person, None, &()),
        0.25
    );
    InfectionManager::<Sir>::remove_modifier(&mut context, person, Age);
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, person, None, &()),
        0.5
    );
    // Infection zeroes the base, but the modifier outlives it.
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, person, None, &()),
        0.0
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility_multiplier(&context, person, &()),
        0.5
    );
}

#[test]
fn function_modifiers_follow_elapsed_time() {
    define_modifier!(Antiviral);
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    // Protection that wanes after a day, as a step function.
    let waning = StepFn::new(0.2).step_at(1.0, 0.5);
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new().susceptibility_fn(move |_, _, t, _| waning.at(t)),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, person, None, &()),
        0.2
    );
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
            0.5
        );
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(ctx, person, ());
        // Treatment effect that ramps in over its first two days, reading
        // the context to check it is the one passed in.
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Antiviral,
            TransmissionModifier::new().infectiousness_fn(|ctx, p, t| {
                assert!(InfectionManager::<Sir>::is_infectious(ctx, p));
                1.0 - 0.25 * t.min(2.0)
            }),
        );
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(1.0));
    });
    context.add_plan(3.0, move |ctx| {
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(0.75));
        // Constant and function factors compose.
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new().infectiousness(0.5),
        );
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(0.375));
        InfectionManager::<Sir>::remove_modifier(ctx, person, Antiviral);
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(0.5));
    });
    context.execute();
    assert_eq!(context.get_current_time(), 3.0);
}

#[test]
fn zero_susceptibility_never_transmits() {
    define_modifier!(Immune);
    let (mut context, people) = sir_context(42, POPULATION, 2.0 / 5.0, 5.0);
    for person in people {
        InfectionManager::<Sir>::set_modifier(
            &mut context,
            person,
            Immune,
            TransmissionModifier::new().susceptibility(0.0),
        );
    }
    TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
    TransmissionManager::<Sir>::seed_infections(&mut context, Person, 5);
    context.execute();
    assert_eq!(sir_infected_count(&context), 5);
}

#[test]
#[should_panic(expected = "is not in [0, 1]")]
fn susceptibility_above_one_panics() {
    define_modifier!(Frail);
    let (mut context, people) = sir_context(42, 10, 2.0, 5.0);
    for person in people {
        InfectionManager::<Sir>::set_modifier(
            &mut context,
            person,
            Frail,
            TransmissionModifier::new().susceptibility(1.5),
        );
    }
    TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
    TransmissionManager::<Sir>::seed_infections(&mut context, Person, 1);
    context.execute();
}

#[test]
fn zero_infectiousness_never_transmits() {
    let infected = run(0.0);
    assert_eq!(infected, 5);
}

#[test]
fn infectiousness_modifier_belongs_to_the_person() {
    define_modifier!(Mask);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(0.5));
    InfectionManager::<Sir>::remove_modifier(&mut context, person, Mask);
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        1.0
    );
    // It survives reinfection.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(0.5));
    // And can be set before someone is ever infected.
    let other = context.add_entity(Person).unwrap();
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        other,
        Mask,
        TransmissionModifier::new().infectiousness(0.25),
    );
    assert_eq!(effective_infectiousness::<Sir>(&context, other), None);
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, other, ());
    assert_eq!(effective_infectiousness::<Sir>(&context, other), Some(0.25));
}

#[test]
fn an_infectiousness_modifier_above_one_raises_the_rate_and_its_bound() {
    define_modifier!(Boost);
    define_modifier!(Mask);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    let bound = |context: &Context| {
        InfectionManager::<Sir>::majorizing_infectiousness_rate_fn(context, person).rate(0.0)
            * TransmissibilityExt::<Sir>::infectiousness_multiplier_bound(context, person)
    };
    // Set before infection, it is in the first forecast.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Boost,
        TransmissionModifier::new().infectiousness(3.0),
    );
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(3.0));
    assert_eq!(bound(&context), 3.0);
    // A factor below one lowers the rate, while keeping the upper bound at
    // the product of factors above one so conditional or windowed reductions
    // never require a reforecast when they deactivate.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(1.5));
    assert_eq!(bound(&context), 3.0);
    InfectionManager::<Sir>::remove_modifier(&mut context, person, Boost);
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(0.5));
    assert_eq!(bound(&context), 1.0);
    // Restoring the boost raises the bound again; removing the mask restores
    // the full boosted rate.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Boost,
        TransmissionModifier::new().infectiousness(3.0),
    );
    InfectionManager::<Sir>::remove_modifier(&mut context, person, Mask);
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(3.0));
    assert_eq!(bound(&context), 3.0);
}

fn run_with_a_boost(boost_time: Option<f64>) -> usize {
    define_modifier!(Boost);
    // R0 of 0.5 unmodified: the outbreak dies out unless boosted.
    let (mut context, _) = sir_context(42, POPULATION, 0.1, 5.0);
    TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
    TransmissionManager::<Sir>::seed_infections(&mut context, Person, 20);
    if let Some(boost_time) = boost_time {
        // Everyone, including the people infectious at the time, whose
        // pending proposals were drawn at the unmodified rate.
        context.add_plan(boost_time, |ctx| {
            let people: Vec<PersonId> = ctx.get_entity_iterator::<Person>().collect();
            for person in people {
                InfectionManager::<Sir>::set_modifier(
                    ctx,
                    person,
                    Boost,
                    TransmissionModifier::new().infectiousness(5.0),
                );
            }
        });
    }
    context.execute();
    sir_infected_count(&context)
}

#[test]
fn raising_an_infectiousness_modifier_mid_infection_reforecasts() {
    let unboosted = run_with_a_boost(None);
    assert!(unboosted < 100, "unexpected final size {unboosted}");
    // R0 of 2.5 from day 1 on. Without the reforecast the loop panics on
    // the first proposal drawn before the boost.
    let boosted = run_with_a_boost(Some(1.0));
    assert!(boosted > 700, "unexpected final size {boosted}");
}

#[test]
fn attempts_follow_infectiousness_modifiers_through_every_kind_of_change() {
    define_modifier!(Boost);
    define_modifier!(Mask);
    define_modifier!(Surge);
    define_modifier!(Antiviral);
    define_modifier!(Wave);
    // The modifier product over each ten days, with the change that starts it.
    // Expected attempts at rate 2:
    // 2 * (10 * (2 + 1 + 2 + 1 + 1 + 3 + 1 + 1 + 4 + 2 + 4) + 5 * (1 + 3)) = 480.
    let mean = mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
        // 2: a boost set before infection.
        InfectionManager::<Counting>::set_modifier(
            &mut context,
            person,
            Boost,
            TransmissionModifier::new().infectiousness(2.0),
        );
        TransmissionManager::<Counting>::seed_infection(&mut context, person);
        // 1: a mask.
        context.add_plan(10.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Mask,
                TransmissionModifier::new().infectiousness(0.5),
            );
        });
        // 2: the mask replaced by a function.
        context.add_plan(20.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Mask,
                TransmissionModifier::new().infectiousness_fn(|_, _, _| 1.0),
            );
        });
        // 1: the boost removed.
        context.add_plan(30.0, move |ctx| {
            InfectionManager::<Counting>::remove_modifier(ctx, person, Boost);
        });
        // 1, then 3 from day 50 to 60, then 1: a time-windowed factor above one.
        context.add_plan(40.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Surge,
                TransmissionModifier::new()
                    .infectiousness(3.0)
                    .clock_time(50.0..60.0),
            );
        });
        // 1: a boost of 4 cancelled by a time-windowed antiviral during [70, 80).
        context.add_plan(65.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Antiviral,
                TransmissionModifier::new()
                    .infectiousness(0.25)
                    .clock_time(70.0..80.0),
            );
        });
        context.add_plan(70.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Boost,
                TransmissionModifier::new().infectiousness(4.0),
            );
        });
        // 4: antiviral window ends at 80 and Boost persists across reinfection.
        context.add_plan(80.0, move |ctx| {
            TransmissionManager::<Counting>::seed_infection(ctx, person);
        });
        // 2: a mask again.
        context.add_plan(90.0, move |ctx| {
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Mask,
                TransmissionModifier::new().infectiousness(0.5),
            );
        });
        // 4: the mask removed.
        context.add_plan(100.0, move |ctx| {
            InfectionManager::<Counting>::remove_modifier(ctx, person, Mask);
        });
        // 1 for five days then 3: a function that rises under its declared
        // maximum, with nothing to announce the rise.
        context.add_plan(110.0, move |ctx| {
            InfectionManager::<Counting>::remove_modifier(ctx, person, Boost);
            InfectionManager::<Counting>::set_modifier(
                ctx,
                person,
                Wave,
                TransmissionModifier::new().infectiousness(StepFn::new(1.0).step_at(5.0, 3.0)),
            );
        });
        context.add_plan(120.0, Context::shutdown);
        context.execute();
        context.get_data(CountingPlugin).attempts.get()
    });
    assert_about(mean, 480.0, 12.0);
}

#[test]
#[should_panic(expected = "multiply to inf")]
fn infectiousness_modifiers_overflowing_panic() {
    define_modifier!(First);
    define_modifier!(Second);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        First,
        TransmissionModifier::new().infectiousness(1e200),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Second,
        TransmissionModifier::new().infectiousness(1e200),
    );
}

#[test]
#[should_panic(expected = "must be finite and non-negative")]
fn a_negative_infectiousness_modifier_panics() {
    define_modifier!(Boost);
    let mut context = Context::new();
    let person = context.add_entity(Person).unwrap();
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Boost,
        TransmissionModifier::new().infectiousness(-0.5),
    );
}

#[test]
fn infectiousness_modifier_fn_measures_time_since_it_was_set() {
    define_modifier!(Mask);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    // Set a day before the infection: elapsed time runs from the set.
    context.add_plan(1.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Mask,
            TransmissionModifier::new().infectiousness_fn(|_, _, t| 1.0 - 0.25 * t.min(2.0)),
        );
    });
    context.add_plan(2.0, move |ctx| {
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(ctx, person, ());
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(0.75));
    });
    context.add_plan(3.0, move |ctx| {
        assert_eq!(effective_infectiousness::<Sir>(ctx, person), Some(0.5));
    });
    context.execute();
    assert_eq!(context.get_current_time(), 3.0);
}

#[test]
fn a_time_windowed_infectiousness_modifier_persists_across_reinfection() {
    define_modifier!(Mask);
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    let antiviral_handle = InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(1.0..),
    );
    context.add_plan(0.5, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.5
        );
    });
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.25
        );
        // Reinfection keeps both per-person modifiers until cleared.
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(ctx, person, ());
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.25
        );
        InfectionManager::<Sir>::clear_modifier(ctx, antiviral_handle);
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.5
        );
    });
    context.execute();
}

#[test]
#[should_panic(expected = "exceeds its forecast")]
fn loop_panics_when_the_forecast_is_not_a_bound() {
    struct Broken;
    impl InfectionManager<Broken> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            RateAssignment::Library(0)
        }
    }
    impl TransmissionManager<Broken> for Context {
        fn forecast_total_infectiousness(&self, person: PersonId) -> impl InvertibleRate {
            // Half the real rate: not a bound.
            InfectionManager::<Broken>::majorizing_infectiousness_rate_fn(self, person).scaled(0.5)
        }

        fn evaluate_forecast(
            &self,
            person: PersonId,
            forecast: f64,
        ) -> Option<ContactAttempt<Person>> {
            let total = InfectionManager::<Broken>::infectiousness_rate(self, person)?;
            TransmissionManager::<Broken>::accept_proposal(self, person, total, forecast);
            None
        }
    }
    let mut context = Context::new();
    context.init_random(3);
    for _ in 0..10 {
        context.add_entity(Person).unwrap();
    }
    InfectionManager::<Broken>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(1.0, 5.0).into()],
    );
    TransmissionManager::<Broken>::setup_transmission_loop(&mut context);
    TransmissionManager::<Broken>::seed_infections(&mut context, Person, 1);
    context.execute();
}

#[test]
fn models_on_different_entities_keep_separate_infections() {
    define_entity!(Animal);
    struct Zoonosis;
    impl InfectionManager<Zoonosis> for Context {
        type Entity = Animal;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _animal: AnimalId,
            _details: &Self::Details,
        ) -> RateAssignment {
            ConstantRateFn::new(1.0, 2.0).into()
        }
    }

    let mut context = Context::new();
    context.init_random(1);
    InfectionManager::<Sir>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(1.0, 5.0).into()],
    );
    let person = context.add_entity(Person).unwrap();
    let animal = context.add_entity(Animal).unwrap();

    InfectionManager::<Zoonosis>::assign_infectiousness_rate_fn(&mut context, animal, ());
    assert!(InfectionManager::<Zoonosis>::is_infectious(
        &context, animal
    ));
    assert!(!InfectionManager::<Sir>::is_infectious(&context, person));

    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    assert_eq!(
        InfectionManager::<Sir>::infectiousness_end_time(&context, person),
        Some(5.0)
    );
    assert_eq!(
        InfectionManager::<Zoonosis>::infectiousness_end_time(&context, animal),
        Some(2.0)
    );
}

// One infector at rate 2 whose attempts are counted and never transmit, with a
// contact multiplier and an optional bound the test changes mid-run.
struct Counting;

struct CountingState {
    multiplier: Cell<f64>,
    /// `None` leaves the default bound: the multiplier now, so each rise
    /// needs a reforecast.
    bound: Cell<Option<f64>>,
    attempts: Cell<usize>,
    reforecast_on_infected: Cell<bool>,
}

impl Default for CountingState {
    fn default() -> Self {
        Self {
            multiplier: Cell::new(1.0),
            bound: Cell::new(None),
            attempts: Cell::new(0),
            reforecast_on_infected: Cell::new(false),
        }
    }
}
define_data_plugin!(CountingPlugin, CountingState, CountingState::default());

const COUNTING_RATE: f64 = 2.0;

impl InfectionManager<Counting> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(COUNTING_RATE, 1000.0).into()
    }

    // Reached once per attempt after both contact and modifier thinning;
    // returns 0 so attempts never transmit.
    fn base_susceptibility(
        &self,
        _person: PersonId,
        _infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        let state = self.get_data(CountingPlugin);
        state.attempts.set(state.attempts.get() + 1);
        0.0
    }

    fn on_infected(
        &mut self,
        _infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        _place: Option<()>,
    ) {
        if self.get_data(CountingPlugin).reforecast_on_infected.get() {
            TransmissionManager::<Counting>::reforecast_transmission(self, infectee);
        }
    }
}

impl TransmissionManager<Counting> for Context {
    fn contact_multiplier(&self, _person: PersonId) -> f64 {
        self.get_data(CountingPlugin).multiplier.get()
    }

    fn max_contact_multiplier(&self, _person: PersonId) -> f64 {
        let state = self.get_data(CountingPlugin);
        state.bound.get().unwrap_or(state.multiplier.get())
    }

    fn sample_contact(&self, person: PersonId) -> Option<ContactAttempt<Person>> {
        Some(ContactAttempt::new(person, ()))
    }
}

/// One infector whose factor is 0 until t = 10, 1 until t = 30, then 3, run
/// to t = 60; returns the number of attempts.
fn run_boosted(seed: u64, reforecast: bool) -> usize {
    let mut context = Context::new();
    context.init_random(seed);
    let person = context.add_entity(Person).unwrap();
    context.get_data(CountingPlugin).multiplier.set(0.0);
    TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
    TransmissionManager::<Counting>::seed_infection(&mut context, person);
    for (time, factor) in [(10.0, 1.0), (30.0, 3.0)] {
        context.add_plan(time, move |context| {
            context.get_data(CountingPlugin).multiplier.set(factor);
            if reforecast {
                TransmissionManager::<Counting>::reforecast_transmission(context, person);
            }
        });
    }
    context.add_plan(60.0, Context::shutdown);
    context.execute();
    context.get_data(CountingPlugin).attempts.get()
}

#[test]
fn reforecast_restarts_an_ended_loop_and_follows_a_rise() {
    // The loop ends at once on a zero forecast; each reforecast picks the new
    // rate up. Expected attempts: 2 * 20 + 6 * 30 = 220 per run.
    let mean = mean_attempts(|seed| run_boosted(seed, true));
    assert_about(mean, 220.0, 8.0);
}

#[test]
fn without_a_reforecast_a_zero_forecast_ends_the_loop() {
    assert_eq!(run_boosted(1, false), 0);
}

#[test]
#[should_panic(expected = "exceeds its forecast")]
fn a_rise_without_a_reforecast_panics() {
    let mut context = Context::new();
    context.init_random(2);
    let person = context.add_entity(Person).unwrap();
    TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
    TransmissionManager::<Counting>::seed_infection(&mut context, person);
    context.add_plan(10.0, |context| {
        context.get_data(CountingPlugin).multiplier.set(3.0);
    });
    context.add_plan(60.0, Context::shutdown);
    context.execute();
}

#[test]
fn reforecast_is_a_no_op_for_someone_never_infected() {
    let mut context = Context::new();
    context.init_random(1);
    let person = context.add_entity(Person).unwrap();
    TransmissionManager::<Counting>::reforecast_transmission(&mut context, person);
    context.execute();
    assert_eq!(context.get_data(CountingPlugin).attempts.get(), 0);
}

/// Mean attempts per run over ten time units at factor 1 (expected 20), after
/// `infect` has infected the one person at time zero.
fn mean_boosted_attempts(infect: impl Fn(&mut Context, PersonId)) -> f64 {
    mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
        infect(&mut context, person);
        context.add_plan(10.0, Context::shutdown);
        context.execute();
        context.get_data(CountingPlugin).attempts.get()
    })
}

#[test]
fn repeated_infection_before_the_loop_starts_leaves_one_loop_running() {
    let mean = mean_boosted_attempts(|context, person| {
        for _ in 0..50 {
            TransmissionManager::<Counting>::seed_infection(context, person);
        }
    });
    assert_about(mean, 20.0, 3.0);
}

#[test]
fn reforecast_in_on_infected_leaves_one_loop_running() {
    let mean = mean_boosted_attempts(|context, person| {
        context
            .get_data(CountingPlugin)
            .reforecast_on_infected
            .set(true);
        TransmissionManager::<Counting>::seed_infection(context, person);
    });
    assert_about(mean, 20.0, 3.0);
}

#[test]
fn reforecast_after_infectiousness_ended_schedules_nothing() {
    let (mut context, people) = sir_context(4, 1, 1.0, 2.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    context.add_plan(5.0, move |context| {
        TransmissionManager::<Sir>::reforecast_transmission(context, person);
    });
    context.execute();
    // Nothing was scheduled past the reforecast itself.
    assert_eq!(context.get_current_time(), 5.0);
}

#[test]
fn infectiousness_duration_is_the_span_of_the_rate_function() {
    let mut context = Context::new();
    context.init_random(4);
    let person = context.add_entity(Person).unwrap();
    assert_eq!(
        InfectionManager::<Sir>::infectiousness_duration(&context, person),
        None
    );
    InfectionManager::<Sir>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(1.0, 2.5).into()],
    );
    context.add_plan(3.0, move |context| {
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(context, person, ());
    });
    context.execute();
    assert_eq!(
        InfectionManager::<Sir>::infectiousness_duration(&context, person),
        Some(2.5)
    );
    assert_eq!(
        InfectionManager::<Sir>::infectiousness_end_time(&context, person),
        Some(5.5)
    );
}

#[test]
fn a_rate_function_can_be_set_directly() {
    // No library and no draw: the infection's course is given.
    let mut context = Context::new();
    context.init_random(4);
    let person = context.add_entity(Person).unwrap();
    InfectionManager::<Sir>::set_infectiousness_rate_fn(
        &mut context,
        person,
        ConstantRateFn::new(0.5, 4.0),
        (),
    );
    assert!(InfectionManager::<Sir>::is_infectious(&context, person));
    assert_eq!(
        InfectionManager::<Sir>::infectiousness_duration(&context, person),
        Some(4.0)
    );
    assert_eq!(effective_infectiousness::<Sir>(&context, person), Some(0.5));
}

#[test]
#[should_panic(expected = "is not in the library of 0")]
fn a_library_index_outside_the_library_panics_at_assignment() {
    let mut context = Context::new();
    context.init_random(4);
    let person = context.add_entity(Person).unwrap();
    // `Sir` draws library index 0, and no library was loaded.
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
}

#[test]
fn two_models_on_one_population_keep_separate_infections() {
    use ixa::core_epi::InfectiousnessAssignedEvent;

    struct Flu;
    struct Rsv;
    define_modifier!(Immune);
    impl InfectionManager<Flu> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            RateAssignment::Library(0)
        }
    }
    impl InfectionManager<Rsv> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            RateAssignment::Library(0)
        }
    }
    impl TransmissionManager<Flu> for Context {}
    impl TransmissionManager<Rsv> for Context {}

    #[derive(Default)]
    struct Assigned {
        flu: usize,
        rsv: usize,
    }
    define_data_plugin!(AssignedPlugin, Assigned, Assigned::default());

    let mut context = Context::new();
    context.init_random(8);
    let people: Vec<PersonId> = (0..200)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();
    // Each model has its own library.
    InfectionManager::<Flu>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(1.0, 3.0).into()],
    );
    InfectionManager::<Rsv>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(0.0, 7.0).into()],
    );
    context.subscribe_to_event(|context, _event: InfectiousnessAssignedEvent<Flu>| {
        context.get_data_mut(AssignedPlugin).flu += 1;
    });
    context.subscribe_to_event(|context, _event: InfectiousnessAssignedEvent<Rsv>| {
        context.get_data_mut(AssignedPlugin).rsv += 1;
    });
    TransmissionManager::<Flu>::setup_transmission_loop(&mut context);
    TransmissionManager::<Rsv>::setup_transmission_loop(&mut context);

    TransmissionManager::<Flu>::seed_infection(&mut context, people[0]);
    TransmissionManager::<Rsv>::seed_infection(&mut context, people[1]);
    assert_eq!(
        InfectionManager::<Flu>::infectiousness_duration(&context, people[0]),
        Some(3.0)
    );
    assert_eq!(
        InfectionManager::<Rsv>::infectiousness_duration(&context, people[0]),
        None
    );
    assert_eq!(
        InfectionManager::<Rsv>::infectiousness_duration(&context, people[1]),
        Some(7.0)
    );
    // Immunity is per model: the RSV case is still susceptible to flu.
    assert_eq!(
        TransmissibilityExt::<Flu>::susceptibility(&context, people[1], None, &()),
        1.0
    );
    InfectionManager::<Flu>::set_modifier(
        &mut context,
        people[2],
        Immune,
        TransmissionModifier::new().susceptibility(0.0),
    );
    assert_eq!(
        TransmissibilityExt::<Rsv>::susceptibility(&context, people[2], None, &()),
        1.0
    );

    context.execute();

    // Flu (R0 3) spreads; RSV has a rate of zero and stays with its seed.
    let mut flu_infected = 0;
    let mut rsv_infected = 0;
    for &person in &people {
        if InfectionManager::<Flu>::infection_time(&context, person).is_some() {
            flu_infected += 1;
        }
        if InfectionManager::<Rsv>::infection_time(&context, person).is_some() {
            rsv_infected += 1;
        }
    }
    assert!(flu_infected > 50, "flu infected {flu_infected}");
    assert_eq!(rsv_infected, 1);
    let assigned = context.get_data(AssignedPlugin);
    assert_eq!(assigned.flu, flu_infected);
    assert_eq!(assigned.rsv, 1);
}

// A model whose every attempt infects the other person, and whose
// `on_infected` reforecasts the infector from inside their own proposal.
struct Chained;

#[derive(Default)]
struct Chain {
    infector: Cell<Option<PersonId>>,
    contact: Cell<Option<PersonId>>,
    attempts: Cell<usize>,
}
define_data_plugin!(ChainPlugin, Chain, Chain::default());

impl InfectionManager<Chained> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(COUNTING_RATE, 1000.0).into()
    }

    fn base_susceptibility(
        &self,
        _person: PersonId,
        _infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        1.0
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        _infectee: PersonId,
        _details: (),
        _place: Option<()>,
    ) {
        if let Some(infector) = infector {
            TransmissionManager::<Chained>::reforecast_transmission(self, infector);
        }
    }
}

impl TransmissionManager<Chained> for Context {
    fn evaluate_forecast(&self, person: PersonId, forecast: f64) -> Option<ContactAttempt<Person>> {
        let chain = self.get_data(ChainPlugin);
        // Only the first infector attempts; the contact's own loop is idle.
        if chain.infector.get() != Some(person) {
            return None;
        }
        let total = InfectionManager::<Chained>::infectiousness_rate(self, person)?;
        if !TransmissionManager::<Chained>::accept_proposal(self, person, total, forecast) {
            return None;
        }
        chain.attempts.set(chain.attempts.get() + 1);
        chain
            .contact
            .get()
            .map(|contact| ContactAttempt::new(contact, ()))
    }
}

#[test]
fn reforecasting_the_infector_from_on_infected_leaves_one_loop_running() {
    // Expected attempts: 2 * 10 = 20 per run, each one a transmission.
    let mean = mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let infector = context.add_entity(Person).unwrap();
        let contact = context.add_entity(Person).unwrap();
        let chain = context.get_data(ChainPlugin);
        chain.infector.set(Some(infector));
        chain.contact.set(Some(contact));
        TransmissionManager::<Chained>::setup_transmission_loop(&mut context);
        TransmissionManager::<Chained>::seed_infection(&mut context, infector);
        context.add_plan(10.0, Context::shutdown);
        context.execute();
        context.get_data(ChainPlugin).attempts.get()
    });
    assert_about(mean, 20.0, 3.0);
}

// Settings through the loop: one infector, counting attempts per setting on
// the setting-first path and on the exact path.
ixa::define_settings!(Place for Person);

const PLACE_RATE: f64 = 0.5;
const PLACE_DURATION: f64 = 2000.0;

#[derive(Default)]
struct PlaceAttempts {
    by_kind: Cell<[usize; MAX_SETTINGS]>,
    /// Whether `Exact` forecasts with the bound that survives membership
    /// changes instead of the multiplier itself.
    bounded: Cell<bool>,
}
define_data_plugin!(PlaceAttemptsPlugin, PlaceAttempts, PlaceAttempts::default());

fn count_place_attempt(
    context: &Context,
    person: PersonId,
    place: Place,
    group: SettingGroupId<Place>,
) {
    if context.sample_setting_contact(person, group).is_some() {
        let attempts = &context.get_data(PlaceAttemptsPlugin).by_kind;
        let mut by_kind = attempts.get();
        by_kind[place.index()] += 1;
        attempts.set(by_kind);
    }
}

struct SettingFirst;
struct Exact;

impl InfectionManager<SettingFirst> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(PLACE_RATE, PLACE_DURATION).into()
    }
}

impl TransmissionManager<SettingFirst> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<Place>(person)
    }

    fn evaluate_forecast(&self, person: PersonId, forecast: f64) -> Option<ContactAttempt<Person>> {
        let (place, group) = self.sample_setting::<Place>(person)?;
        let total = InfectionManager::<SettingFirst>::infectiousness_rate(self, person)?
            * self.setting_member_multiplier(person, group);
        if TransmissionManager::<SettingFirst>::accept_proposal(self, person, total, forecast) {
            count_place_attempt(self, person, place, group);
        }
        None
    }
}

impl InfectionManager<Exact> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (Place, SettingGroupId<Place>);

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(PLACE_RATE, PLACE_DURATION).into()
    }
}

impl TransmissionManager<Exact> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        self.current_setting_multiplier::<Place>(person)
    }

    // Unbounded, the forecast is the multiplier itself and no proposal is
    // rejected.
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        if self.get_data(PlaceAttemptsPlugin).bounded.get() {
            self.max_setting_multiplier::<Place>(person)
        } else {
            self.current_setting_multiplier::<Place>(person)
        }
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (Place, SettingGroupId<Place>)>> {
        let attempt = TransmissionManager::<Exact>::sample_setting_attempt::<Place>(self, person)?;
        if let Some((place, _group)) = attempt.place {
            let attempts = &self.get_data(PlaceAttemptsPlugin).by_kind;
            let mut by_kind = attempts.get();
            by_kind[place.index()] += 1;
            attempts.set(by_kind);
        }
        None
    }
}

/// Thirty people; the infector is at home with 3 others (multiplier 3), at
/// work with 16 others (alpha 0.5, multiplier 4), in the community
/// (multiplier 1) and has no school. Returns the infector.
fn place_population(context: &mut Context) -> PersonId {
    let home = context.add_setting_kind::<Place>("home", 1.0);
    let school = context.add_setting_kind::<Place>("school", 1.0);
    let work = context.add_setting_kind::<Place>("work", 0.5);
    let community = context.add_setting_kind::<Place>("community", 0.0);
    let people: Vec<PersonId> = (0..30)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();
    let household = context.create_setting_group(home, ());
    for &person in &people[..4] {
        context.add_setting_member(household, person);
    }
    let workplace = context.create_setting_group(work, ());
    for &person in &people[..17] {
        context.add_setting_member(workplace, person);
    }
    let class = context.create_setting_group(school, ());
    for &person in &people[10..20] {
        context.add_setting_member(class, person);
    }
    context.create_population_setting_group(community, ());
    context.set_itinerary_assignment(Itinerary::new([
        (home, 0.4),
        (school, 0.2),
        (work, 0.3),
        (community, 0.1),
    ]));
    people[0]
}

#[test]
fn every_settings_path_attempts_in_each_setting_at_ratio_times_multiplier() {
    // Under full participation symmetry, people[0] has normalized shares:
    //   home = 0.5, work = 0.375, community = 0.125 (school = 0).
    // Effective group sizes P_g across the 30 people:
    //   home (alpha = 1.0):      4 * 0.5 = 2.0
    //   work (alpha = 0.5):      4 * 0.375 + 6 * 0.75 + 7 * 0.5 = 9.5
    //   community (alpha = 0.0): 4 * 0.125 + 6 * 0.25 + 7/6 + 3/3 + 10 = 85/6
    let per_unit = PLACE_RATE * PLACE_DURATION;
    let p_home = 2.0_f64;
    let p_work = 9.5_f64;
    let p_comm = 85.0_f64 / 6.0;
    let expected = [
        per_unit * 0.5 * (p_home - 0.5),
        0.0,
        per_unit * 0.375 * (p_work - 0.375) / p_work.sqrt(),
        per_unit * 0.125 * (p_comm - 0.125) / p_comm,
    ];
    for path in ["setting first", "exact", "bounded exact"] {
        let mut context = Context::new();
        context.init_random(11);
        let infector = place_population(&mut context);
        if path == "setting first" {
            TransmissionManager::<SettingFirst>::setup_transmission_loop(&mut context);
            TransmissionManager::<SettingFirst>::seed_infection(&mut context, infector);
        } else {
            let bounded = path == "bounded exact";
            context.get_data(PlaceAttemptsPlugin).bounded.set(bounded);
            TransmissionManager::<Exact>::setup_transmission_loop(&mut context);
            TransmissionManager::<Exact>::seed_infection(&mut context, infector);
        }
        context.execute();
        let attempts = context.get_data(PlaceAttemptsPlugin).by_kind.get();
        for (place, &expected) in expected.iter().enumerate() {
            let observed = attempts[place] as f64;
            assert!(
                (observed - expected).abs() <= 4.0 * expected.sqrt(),
                "{path}, kind {place}: {observed} attempts, expected {expected}"
            );
        }
    }
}

// A model in the three-method form that records where each transmission
// happened.
struct Traced;

type TraceEntry = (
    Option<PersonId>,
    PersonId,
    Option<(Place, SettingGroupId<Place>)>,
);

#[derive(Default)]
struct Trace(Vec<TraceEntry>);
define_data_plugin!(TracePlugin, Trace, Trace::default());

impl InfectionManager<Traced> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (Place, SettingGroupId<Place>);

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        _details: &Self::Details,
    ) -> RateAssignment {
        ConstantRateFn::new(0.5, 3.0).into()
    }

    fn on_infected(
        &mut self,
        infector: Option<PersonId>,
        infectee: PersonId,
        _details: (),
        place: Option<(Place, SettingGroupId<Place>)>,
    ) {
        self.get_data_mut(TracePlugin)
            .0
            .push((infector, infectee, place));
    }
}

impl TransmissionManager<Traced> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        self.current_setting_multiplier::<Place>(person)
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (Place, SettingGroupId<Place>)>> {
        TransmissionManager::<Traced>::sample_setting_attempt::<Place>(self, person)
    }
}

#[test]
fn on_infected_is_told_the_setting_the_contact_draw_returned() {
    let mut context = Context::new();
    context.init_random(5);
    let seed = place_population(&mut context);
    TransmissionManager::<Traced>::setup_transmission_loop(&mut context);
    TransmissionManager::<Traced>::seed_infection(&mut context, seed);
    context.execute();

    let trace = context.get_data(TracePlugin).0.clone();
    assert_eq!(trace[0], (None, seed, None));
    assert!(trace.len() > 5, "only {} infections", trace.len());
    for &(infector, infectee, place) in &trace[1..] {
        let infector = infector.expect("a transmission has an infector");
        let (setting, group) = place.expect("a transmission has a setting place");
        // They share the group the attempt happened in.
        assert_eq!(context.setting_group(infector, setting), Some(group));
        assert_eq!(context.setting_group(infectee, setting), Some(group));
    }
}

#[test]
fn attempts_follow_the_multiplier_under_a_larger_bound() {
    // Bound 4 throughout; the multiplier is 1 until t = 10 and 3 until
    // t = 30, with no reforecast. Expected attempts: 2 * (10 + 3 * 20) = 140.
    let mean = mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        let state = context.get_data(CountingPlugin);
        state.bound.set(Some(4.0));
        TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
        TransmissionManager::<Counting>::seed_infection(&mut context, person);
        context.add_plan(10.0, |context| {
            context.get_data(CountingPlugin).multiplier.set(3.0);
        });
        context.add_plan(30.0, Context::shutdown);
        context.execute();
        context.get_data(CountingPlugin).attempts.get()
    });
    assert_about(mean, 140.0, 6.0);
}

#[test]
#[should_panic(expected = "must be finite and non-negative")]
fn an_infinite_bound_panics_instead_of_proposing_forever() {
    let mut context = Context::new();
    context.init_random(1);
    let person = context.add_entity(Person).unwrap();
    let state = context.get_data(CountingPlugin);
    state.bound.set(Some(f64::INFINITY));
    TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
    TransmissionManager::<Counting>::seed_infection(&mut context, person);
    context.execute();
}

#[test]
fn a_time_windowed_modifier_can_be_set_before_infection_and_ignores_past_windows() {
    define_modifier!(Mask);
    define_modifier!(Expired);
    let mut context = Context::new();
    context.init_random(1);
    let person = context.add_entity(Person).unwrap();
    InfectionManager::<Sir>::load_infectiousness_rate_library(
        &mut context,
        vec![ConstantRateFn::new(1.0, 10.0).into()],
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(1.0..2.0),
    );
    context.add_plan(0.5, move |ctx| {
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(ctx, person, ());
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            1.0
        );
    });
    context.add_plan(1.5, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.5
        );
        // A window that has already ended is ignored at installation.
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Expired,
            TransmissionModifier::new()
                .infectiousness(3.0)
                .clock_time(0.0..1.0),
        );
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier_bound(ctx, person),
            1.0
        );
    });
    context.add_plan(2.5, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            1.0
        );
    });
    context.execute();
}

#[test]
fn a_proposal_just_after_a_curve_leaves_zero_stays_under_its_forecast() {
    // A steep total rising from zero: near the start a float's worth of time
    // is a large relative change in the rate.
    struct Steep;
    impl InfectionManager<Steep> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            EmpiricalRateFn::new(vec![[0.0, 0.0], [2.0, 1.0], [6.0, 0.0]], 1.0).into()
        }
    }
    impl TransmissionManager<Steep> for Context {
        fn contact_multiplier(&self, _person: PersonId) -> f64 {
            1e12
        }

        fn sample_contact(&self, _person: PersonId) -> Option<ContactAttempt<Person>> {
            None
        }
    }
    for seed in 0..20 {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Steep>::setup_transmission_loop(&mut context);
        context.add_plan(100.3, move |ctx| {
            TransmissionManager::<Steep>::seed_infection(ctx, person);
        });
        context.add_plan(100.3 + 1e-5, Context::shutdown);
        context.execute();
    }
}

#[test]
fn a_reinfection_at_the_same_time_keeps_time_windowed_modifiers() {
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(1.0..),
    );
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.25
        );
    });
    context.execute();
}

#[test]
fn setting_a_modifier_of_the_same_kind_replaces_it_and_distinct_kinds_compose() {
    define_modifier!(Mask);
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.1)
            .clock_time(1.0..2.0),
    );
    for (time, expected) in [(0.5, 0.5), (1.5, 0.05), (3.0, 0.5)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected
            );
        });
    }
    // Setting Mask again replaces it rather than stacking; clearing removes it.
    context.add_plan(4.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Mask,
            TransmissionModifier::new()
                .infectiousness(0.1)
                .clock_time(5.0..),
        );
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            1.0
        );
    });
    context.add_plan(6.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.1
        );
        InfectionManager::<Sir>::remove_modifier(ctx, person, Mask);
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            1.0
        );
    });
    context.execute();
    assert_eq!(context.get_current_time(), 6.0);
}

#[test]
fn a_time_windowed_modifier_expires_after_infectiousness_ran_out() {
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 3.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(1.0..5.0),
    );
    for (time, expected) in [(2.0, 0.25), (4.0, 0.25), (6.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected,
                "at time {time}"
            );
        });
    }
    context.execute();
}

#[test]
fn time_windowed_modifiers_do_not_keep_the_simulation_running() {
    define_modifier!(Antiviral);
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 1, 1.0, 3.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(1.0..400.0),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .clock_time(14.0..730.0),
    );
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.25
        );
    });
    context.execute();
    assert_eq!(context.get_current_time(), 2.0);
}

#[test]
fn people_infected_before_the_loop_is_set_up_still_transmit() {
    let (mut context, _) = sir_context(42, 500, 1.0, 5.0);
    TransmissionManager::<Sir>::seed_infections(&mut context, Person, 5);
    TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
    context.execute();
    assert!(sir_infected_count(&context) > 400);
}

#[test]
fn setting_up_the_loop_twice_changes_nothing() {
    let outbreak = |setups: usize| {
        let (mut context, _) = sir_context(42, 500, 0.4, 5.0);
        for _ in 0..setups {
            TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
        }
        TransmissionManager::<Sir>::seed_infections(&mut context, Person, 5);
        // A second setup after infections does not restart their loops either.
        if setups > 1 {
            TransmissionManager::<Sir>::setup_transmission_loop(&mut context);
        }
        context.execute();
        (sir_infected_count(&context), context.get_current_time())
    };
    assert_eq!(outbreak(1), outbreak(2));
}

#[test]
#[should_panic(expected = "cannot be loaded once anyone is infected")]
fn loading_the_rate_library_after_an_infection_panics() {
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, people[0], ());
    InfectionManager::<Sir>::load_infectiousness_rate_library(&mut context, vec![]);
}

#[test]
#[should_panic(expected = "must be finite and non-negative")]
fn a_negative_susceptibility_modifier_panics_at_the_call() {
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        people[0],
        Vaccine,
        TransmissionModifier::new()
            .susceptibility(-1.0)
            .clock_time(1.0..),
    );
}

#[test]
fn a_replacement_modifier_outlives_clearing_an_earlier_handle() {
    define_modifier!(Antiviral);
    define_modifier!(Staged);
    let (mut context, people) = sir_context(1, 1, 1.0, 100.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    let first_handle = InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(1.0..5.0),
    );
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.5
        );
    });
    context.add_plan(3.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Antiviral,
            TransmissionModifier::new()
                .infectiousness(0.2)
                .clock_time(3.0..10.0),
        );
    });
    // Clearing the stale handle does not remove the replacement.
    context.add_plan(5.0, move |ctx| {
        InfectionManager::<Sir>::clear_modifier(ctx, first_handle);
    });
    for (time, expected) in [(4.0, 0.2), (7.0, 0.2), (11.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected,
                "at time {time}"
            );
        });
    }
    // A piecewise schedule on one kind can also be expressed with StepFn + clock_time.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Staged,
        TransmissionModifier::new()
            .infectiousness(StepFn::new(0.5).step_at(2.0, 0.2))
            .clock_time(21.0..30.0),
    );
    for (time, expected) in [(22.0, 0.5), (24.0, 0.2), (27.0, 0.2), (31.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected,
                "at time {time}"
            );
        });
    }
    context.execute();
}

#[test]
fn a_later_set_replaces_an_earlier_time_windowed_modifier() {
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 100.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    for (factor, start, end) in [(0.5, 10.0, 20.0), (0.2, 5.0, 40.0)] {
        InfectionManager::<Sir>::set_modifier(
            &mut context,
            person,
            Antiviral,
            TransmissionModifier::new()
                .infectiousness(factor)
                .clock_time(start..end),
        );
    }
    for (time, expected) in [(7.0, 0.2), (15.0, 0.2), (25.0, 0.2), (45.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected,
                "at time {time}"
            );
        });
    }
    context.execute();
}

#[test]
#[should_panic(expected = "must be before end")]
fn a_modifier_clock_time_that_ends_before_it_starts_panics() {
    define_modifier!(Antiviral);
    let (mut context, people) = sir_context(1, 1, 1.0, 100.0);
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, people[0], ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        people[0],
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(5.0..2.0),
    );
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Variant {
    #[default]
    Alpha,
    Beta,
}

/// Two variants as infection details: Beta infects people who had Alpha,
/// Alpha does not infect people who had Beta.
struct Strains;

const ALPHA_DURATION: f64 = 5.0;
const BETA_DURATION: f64 = 4.0;

impl InfectionManager<Strains> for Context {
    type Entity = Person;
    type Details = Variant;
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        variant: &Variant,
    ) -> RateAssignment {
        match variant {
            Variant::Alpha => ConstantRateFn::new(0.6, ALPHA_DURATION).into(),
            Variant::Beta => ConstantRateFn::new(0.75, BETA_DURATION).into(),
        }
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        _infector: Option<PersonId>,
        variant: &Variant,
    ) -> f64 {
        match InfectionManager::<Strains>::infection_details(self, person) {
            None => 1.0,
            Some(Variant::Alpha) if *variant == Variant::Beta => 1.0,
            Some(_) => 0.0,
        }
    }
}

impl TransmissionManager<Strains> for Context {
    // An infection carries the infector's variant.
    fn details_from(&self, infector: PersonId) -> Variant {
        *InfectionManager::<Strains>::infection_details(self, infector)
            .expect("an infector is infected")
    }
}

fn strains_context(seed: u64, people: usize) -> (Context, Vec<PersonId>) {
    let mut context = Context::new();
    context.init_random(seed);
    let people = (0..people)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();
    (context, people)
}

fn count_with_variant(context: &Context, variant: Variant) -> usize {
    context
        .get_entity_iterator::<Person>()
        .filter(|&p| InfectionManager::<Strains>::infection_details(context, p) == Some(&variant))
        .count()
}

#[test]
fn infection_details_are_stored_and_choose_the_rate_function() {
    let (mut context, people) = strains_context(1, 2);
    assert_eq!(
        InfectionManager::<Strains>::infection_details(&context, people[0]),
        None
    );
    TransmissionManager::<Strains>::seed_infection(&mut context, people[0]);
    TransmissionManager::<Strains>::transmit(&mut context, None, people[1], Variant::Beta, None);
    for (person, variant, duration) in [
        (people[0], Variant::Alpha, ALPHA_DURATION),
        (people[1], Variant::Beta, BETA_DURATION),
    ] {
        assert_eq!(
            InfectionManager::<Strains>::infection_details(&context, person),
            Some(&variant)
        );
        assert_eq!(
            InfectionManager::<Strains>::infectiousness_duration(&context, person),
            Some(duration)
        );
    }
}

#[test]
fn susceptibility_depends_on_the_details_of_the_attempt() {
    define_modifier!(Vaccine);
    let (mut context, people) = strains_context(1, 2);
    let (had_alpha, naive) = (people[0], people[1]);
    TransmissionManager::<Strains>::seed_infection(&mut context, had_alpha);
    for (variant, expected) in [(Variant::Alpha, 0.0), (Variant::Beta, 1.0)] {
        assert_eq!(
            TransmissibilityExt::<Strains>::susceptibility(&context, had_alpha, None, &variant),
            expected
        );
    }

    // A vaccine that protects better against Alpha than against Beta.
    InfectionManager::<Strains>::set_modifier(
        &mut context,
        naive,
        Vaccine,
        TransmissionModifier::new().susceptibility_fn(|_, _, _, variant| match variant {
            Variant::Alpha => 0.1,
            Variant::Beta => 0.8,
        }),
    );
    for (variant, expected) in [(Variant::Alpha, 0.1), (Variant::Beta, 0.8)] {
        assert_eq!(
            TransmissibilityExt::<Strains>::susceptibility(&context, naive, None, &variant),
            expected
        );
        assert_eq!(
            TransmissibilityExt::<Strains>::susceptibility_multiplier(&context, naive, &variant),
            expected
        );
    }
}

/// Run a wave of `first`, then seed `second` once the wave is over. Returns
/// how many people had been infected before the second seeding, and how many
/// ended with each variant as their latest infection.
fn two_waves(first: Variant, second: Variant) -> (usize, usize, usize) {
    const SEEDS: usize = 5;
    let (mut context, _) = strains_context(7, 500);
    TransmissionManager::<Strains>::setup_transmission_loop(&mut context);
    TransmissionManager::<Strains>::seed_infections_with(&mut context, Person, SEEDS, first);
    let infected_in_first_wave = std::rc::Rc::new(Cell::new(0));
    let recorded = infected_in_first_wave.clone();
    context.add_plan(200.0, move |ctx| {
        assert_eq!(count_with_variant(ctx, second), 0);
        recorded.set(count_with_variant(ctx, first));
        TransmissionManager::<Strains>::seed_infections_with(ctx, Person, SEEDS, second);
    });
    context.execute();
    (
        infected_in_first_wave.get(),
        count_with_variant(&context, Variant::Alpha),
        count_with_variant(&context, Variant::Beta),
    )
}

#[test]
fn a_variant_spreads_through_people_immune_to_another() {
    let (first_wave, alpha, beta) = two_waves(Variant::Alpha, Variant::Beta);
    assert!(first_wave > 400, "Alpha wave infected only {first_wave}");
    // Beta meets no immunity, so it reinfects most of the Alpha wave.
    assert!(beta > 400, "Beta wave infected only {beta}");
    assert!(alpha < first_wave);
}

#[test]
fn a_variant_does_not_spread_through_people_immune_to_it() {
    const SEEDS: usize = 5;
    let (first_wave, alpha, beta) = two_waves(Variant::Beta, Variant::Alpha);
    assert!(first_wave > 400, "Beta wave infected only {first_wave}");
    // Only the seeds, who are infected whatever their susceptibility, and
    // people the Beta wave missed can end with Alpha.
    assert!(alpha >= SEEDS);
    assert!(beta >= first_wave - SEEDS);
    assert!(alpha <= SEEDS + (500 - first_wave));
}

#[test]
fn a_susceptibility_modifier_thins_attempts_by_variant() {
    define_modifier!(Vaccine);
    const TRIALS: u64 = 400;
    // Each variant makes three attempts on average on the one contact, who
    // is protected against Beta only.
    for (variant, protection, expected) in [
        (Variant::Alpha, 1.0, 1.0 - (-3.0f64).exp()),
        (Variant::Beta, 0.25, 1.0 - (-0.75f64).exp()),
    ] {
        let mut infected = 0;
        for seed in 0..TRIALS {
            let (mut context, people) = strains_context(seed, 2);
            TransmissionManager::<Strains>::setup_transmission_loop(&mut context);
            InfectionManager::<Strains>::set_modifier(
                &mut context,
                people[1],
                Vaccine,
                TransmissionModifier::new().susceptibility_fn(|_, _, _, variant| match variant {
                    Variant::Alpha => 1.0,
                    Variant::Beta => 0.25,
                }),
            );
            TransmissionManager::<Strains>::transmit(&mut context, None, people[0], variant, None);
            context.execute();
            if InfectionManager::<Strains>::infection_details(&context, people[1]).is_some() {
                infected += 1;
            }
        }
        let share = infected as f64 / TRIALS as f64;
        assert!(
            (share - expected).abs() < 0.07,
            "{variant:?} with protection {protection}: expected {expected}, got {share}"
        );
    }
}

define_property!(struct Blocked(bool), Person, default_const = Blocked(false));

/// Susceptibility that depends on the infector: nobody catches it from
/// someone who is `Blocked`.
struct BySource;

impl InfectionManager<BySource> for Context {
    type Entity = Person;
    type Details = ();
    type Place = ();

    fn draw_infectiousness_rate_fn(&mut self, _person: PersonId, _details: &()) -> RateAssignment {
        ConstantRateFn::new(2.0, 5.0).into()
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        infector: Option<PersonId>,
        _details: &(),
    ) -> f64 {
        let blocked = infector.is_some_and(|infector| self.get_property::<_, Blocked>(infector).0);
        if blocked || InfectionManager::<BySource>::infection_time(self, person).is_some() {
            0.0
        } else {
            1.0
        }
    }
}

impl TransmissionManager<BySource> for Context {}

#[test]
fn susceptibility_can_depend_on_the_infector() {
    for (blocked, expected) in [(true, 1), (false, 20)] {
        let mut context = Context::new();
        context.init_random(3);
        let people: Vec<PersonId> = (0..20)
            .map(|_| context.add_entity(Person).unwrap())
            .collect();
        context.set_property(people[0], Blocked(blocked));
        TransmissionManager::<BySource>::setup_transmission_loop(&mut context);
        TransmissionManager::<BySource>::seed_infection(&mut context, people[0]);
        context.execute();
        let infected = people
            .iter()
            .filter(|&&p| InfectionManager::<BySource>::infection_time(&context, p).is_some())
            .count();
        assert_eq!(infected, expected, "blocked: {blocked}");
        // Asked with no infector, a never-infected person is susceptible.
        if blocked {
            assert_eq!(
                TransmissibilityExt::<BySource>::susceptibility(&context, people[1], None, &()),
                1.0
            );
        }
    }
}

define_property!(struct Masked(bool), Person, default_const = Masked(false));

define_modifier!(Masking);

/// Half the factor for someone who is `Masked`.
fn masking(context: &Context, person: PersonId) -> f64 {
    if context.get_property::<_, Masked>(person).0 {
        0.5
    } else {
        1.0
    }
}

#[test]
fn population_modifiers_apply_to_everyone_and_multiply_with_a_persons_own() {
    define_modifier!(Treated);
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 2, 1.0, 100.0);
    let (masked, unmasked) = (people[0], people[1]);
    context.set_property(masked, Masked(true));
    for &person in &people {
        InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    }
    let infectiousness =
        |context: &Context, person| effective_infectiousness::<Sir>(context, person);

    InfectionManager::<Sir>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new().infectiousness_fn(|ctx, person, _| masking(ctx, person)),
    );
    assert_eq!(infectiousness(&context, masked), Some(0.5));
    assert_eq!(infectiousness(&context, unmasked), Some(1.0));
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, masked),
        0.5
    );
    // It reads the property at every call.
    context.set_property(unmasked, Masked(true));
    assert_eq!(infectiousness(&context, unmasked), Some(0.5));

    InfectionManager::<Sir>::set_modifier(
        &mut context,
        masked,
        Treated,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(infectiousness(&context, masked), Some(0.25));

    // Setting the key again replaces it; clearing it restores the rest.
    InfectionManager::<Sir>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new().infectiousness(0.2),
    );
    assert_eq!(infectiousness(&context, masked), Some(0.1));
    InfectionManager::<Sir>::clear_policy(&mut context, Masking);
    assert_eq!(infectiousness(&context, masked), Some(0.5));

    let never_infected = context.add_entity(Person).unwrap();
    context.set_property(never_infected, Masked(true));
    InfectionManager::<Sir>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new()
            .susceptibility_fn(|context, person, _elapsed, _details| masking(context, person)),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        never_infected,
        Vaccine,
        TransmissionModifier::new().susceptibility(0.5),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, never_infected, None, &()),
        0.25
    );
    InfectionManager::<Sir>::clear_policy(&mut context, Masking);
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility(&context, never_infected, None, &()),
        0.5
    );
}

#[test]
fn a_population_susceptibility_modifier_sees_the_details() {
    let (mut context, people) = strains_context(1, 1);
    InfectionManager::<Strains>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new().susceptibility_fn(|_context, _person, _elapsed, variant| {
            match variant {
                Variant::Alpha => 0.1,
                Variant::Beta => 0.8,
            }
        }),
    );
    for (variant, expected) in [(Variant::Alpha, 0.1), (Variant::Beta, 0.8)] {
        assert_eq!(
            TransmissibilityExt::<Strains>::susceptibility(&context, people[0], None, &variant),
            expected
        );
    }
}

#[test]
fn attempts_follow_population_modifiers_through_every_kind_of_change() {
    define_modifier!(Surge);
    // Rate 2. Unmasked to t = 10 (20 attempts), masked to 20 (10), unmasked
    // to 30 (20), a surge of 3 to 40 (60), then none to 50 (20): 130.
    let mean = mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
        InfectionManager::<Counting>::set_policy(
            &mut context,
            Masking,
            TransmissionModifier::new().infectiousness_fn(|ctx, p, _| masking(ctx, p)),
        );
        TransmissionManager::<Counting>::seed_infection(&mut context, person);
        // Within the bound of one, so neither change needs a reforecast.
        context.add_plan(10.0, move |ctx| ctx.set_property(person, Masked(true)));
        context.add_plan(20.0, move |ctx| ctx.set_property(person, Masked(false)));
        // Raises the bound, so the loop reforecasts by itself.
        context.add_plan(30.0, |ctx| {
            InfectionManager::<Counting>::set_policy(
                ctx,
                Surge,
                TransmissionModifier::new().infectiousness(3.0),
            );
        });
        context.add_plan(40.0, |ctx| {
            InfectionManager::<Counting>::clear_policy(ctx, Surge);
        });
        context.add_plan(50.0, Context::shutdown);
        context.execute();
        context.get_data(CountingPlugin).attempts.get()
    });
    assert_about(mean, 130.0, 6.0);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "infectiousness modifier must return finite values in [0, 1]")]
fn a_population_infectiousness_modifier_above_its_maximum_panics() {
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, people[0], ());
    InfectionManager::<Sir>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new().infectiousness_fn(|_, _, _| 2.0),
    );
    let _ = effective_infectiousness::<Sir>(&context, people[0]);
}

#[test]
fn a_population_modifier_can_follow_simulation_time() {
    define_modifier!(Lockdown);
    // Rate 2, cut to a quarter from t = 10 to t = 20, run to t = 30:
    // 20 + 5 + 20 = 45 attempts. The steps need no reforecast.
    let mean = mean_attempts(|seed| {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Counting>::setup_transmission_loop(&mut context);
        let contact = StepFn::new(1.0).step_at(10.0, 0.25).step_at(20.0, 1.0);
        InfectionManager::<Counting>::set_policy(
            &mut context,
            Lockdown,
            TransmissionModifier::new().infectiousness_fn(move |context, _person, _elapsed| {
                contact.at(context.get_current_time())
            }),
        );
        TransmissionManager::<Counting>::seed_infection(&mut context, person);
        context.add_plan(30.0, Context::shutdown);
        context.execute();
        context.get_data(CountingPlugin).attempts.get()
    });
    assert_about(mean, 45.0, 4.0);
}

#[test]
#[should_panic(expected = "must be finite and positive")]
fn accept_proposal_rejects_zero_forecast() {
    let (context, people) = sir_context(1, 1, 1.0, 5.0);
    let _ = TransmissionManager::<Sir>::accept_proposal(&context, people[0], 0.0, 0.0);
}

#[test]
#[should_panic(expected = "must be finite and positive")]
fn accept_proposal_rejects_infinite_forecast() {
    let (context, people) = sir_context(1, 1, 1.0, 5.0);
    let _ = TransmissionManager::<Sir>::accept_proposal(&context, people[0], 1.0, f64::INFINITY);
}

#[test]
fn replacing_and_clearing_susceptibility_modifiers_do_not_clobber_newer_installations() {
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 1, 1.0, 100.0);
    let person = people[0];

    // A piecewise susceptibility schedule using StepFn + clock_time.
    let first_handle = InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new()
            .susceptibility(StepFn::new(0.5).step_at(2.0, 0.2))
            .clock_time(1.0..10.0),
    );
    for (time, expected) in [(2.0, 0.5), (4.0, 0.2), (7.0, 0.2), (11.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
                expected,
                "at time {time}"
            );
        });
    }

    // A later set immediately replaces an earlier time-windowed modifier,
    // and clearing the earlier handle leaves the replacement untouched.
    context.add_plan(12.0, move |ctx| {
        let superseded = InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new()
                .susceptibility(0.6)
                .clock_time(20.0..30.0),
        );
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new()
                .susceptibility(0.3)
                .clock_time(15.0..40.0),
        );
        InfectionManager::<Sir>::clear_modifier(ctx, first_handle);
        InfectionManager::<Sir>::clear_modifier(ctx, superseded);
    });
    for (time, expected) in [(17.0, 0.3), (25.0, 0.3), (35.0, 0.3), (45.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
                expected,
                "at time {time}"
            );
        });
    }

    // Replacing a time-windowed modifier with an unbounded one keeps it active
    // past the earlier window's end.
    context.add_plan(46.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new()
                .susceptibility(0.5)
                .clock_time(50.0..60.0),
        );
    });
    context.add_plan(55.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new().susceptibility(0.1),
        );
    });
    context.add_plan(65.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
            0.1
        );
    });
    context.execute();
}

#[test]
fn a_time_windowed_susceptibility_policy_composes_with_the_persons_own_of_the_same_key() {
    define_modifier!(Vaccine);
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new().susceptibility(0.5),
    );
    InfectionManager::<Sir>::set_policy(
        &mut context,
        Vaccine,
        TransmissionModifier::new()
            .susceptibility(0.2)
            .clock_time(1.0..2.0),
    );
    for (time, expected) in [(0.5, 0.5), (1.5, 0.1), (3.0, 0.5)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
                expected,
                "at time {time}"
            );
        });
    }
    // Removing the per-person modifier leaves the policy; clearing the policy
    // restores susceptibility to 1.0.
    context.add_plan(4.0, move |ctx| {
        InfectionManager::<Sir>::set_policy(
            ctx,
            Vaccine,
            TransmissionModifier::new()
                .susceptibility(0.2)
                .clock_time(5.0..),
        );
    });
    context.add_plan(6.0, move |ctx| {
        InfectionManager::<Sir>::remove_modifier(ctx, person, Vaccine);
        assert_eq!(
            TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
            0.2
        );
        InfectionManager::<Sir>::clear_policy(ctx, Vaccine);
        assert_eq!(
            TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
            1.0
        );
    });
    context.execute();
}

#[test]
fn removing_a_modifier_cancels_its_clock_time_window_before_it_starts() {
    define_modifier!(Antiviral);
    define_modifier!(Vaccine);
    define_modifier!(Mask);
    let (mut context, people) = sir_context(1, 1, 1.0, 20.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(1.0..3.0),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Vaccine,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .clock_time(1.0..3.0),
    );
    // Another modifier's window is not cancelled.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .clock_time(1.0..3.0),
    );
    context.add_plan(0.5, move |ctx| {
        InfectionManager::<Sir>::remove_modifier(ctx, person, Antiviral);
        InfectionManager::<Sir>::remove_modifier(ctx, person, Vaccine);
    });
    context.add_plan(2.0, move |ctx| {
        assert_eq!(
            TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
            0.5
        );
        assert_eq!(
            TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
            1.0
        );
    });
    // A modifier set after the removal applies as usual.
    context.add_plan(4.0, move |ctx| {
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Antiviral,
            TransmissionModifier::new()
                .infectiousness(0.25)
                .clock_time(5.0..7.0),
        );
        InfectionManager::<Sir>::set_modifier(
            ctx,
            person,
            Vaccine,
            TransmissionModifier::new()
                .susceptibility(0.5)
                .clock_time(5.0..7.0),
        );
    });
    for (time, expected_infectiousness, expected_susceptibility) in
        [(6.0, 0.25, 0.5), (8.0, 1.0, 1.0)]
    {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected_infectiousness,
                "at time {time}"
            );
            assert_eq!(
                TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &()),
                expected_susceptibility,
                "at time {time}"
            );
        });
    }
    context.execute();
}

#[test]
fn step_up_empirical_rate_stays_under_forecast() {
    struct Stepped;
    impl InfectionManager<Stepped> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            EmpiricalRateFn::new(vec![[0.0, 0.5], [1.0, 0.5], [1.0, 50.0], [2.0, 50.0]], 1.0).into()
        }
    }
    impl TransmissionManager<Stepped> for Context {
        fn sample_contact(&self, _person: PersonId) -> Option<ContactAttempt<Person>> {
            None
        }
    }
    for seed in 0..20 {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<Stepped>::setup_transmission_loop(&mut context);
        context.add_plan(100.3, move |ctx| {
            TransmissionManager::<Stepped>::seed_infection(ctx, person);
        });
        context.execute();
    }
}

/// Immune to every variant ever had, read from the infection history.
struct Recurrent;

impl InfectionManager<Recurrent> for Context {
    type Entity = Person;
    type Details = Variant;
    type Place = ();

    fn draw_infectiousness_rate_fn(
        &mut self,
        _person: PersonId,
        variant: &Variant,
    ) -> RateAssignment {
        match variant {
            Variant::Alpha => ConstantRateFn::new(0.6, ALPHA_DURATION).into(),
            Variant::Beta => ConstantRateFn::new(0.75, BETA_DURATION).into(),
        }
    }

    fn base_susceptibility(
        &self,
        person: PersonId,
        _infector: Option<PersonId>,
        variant: &Variant,
    ) -> f64 {
        let has_it =
            InfectionManager::<Recurrent>::infection_details(self, person) == Some(variant);
        let had_it = InfectionManager::<Recurrent>::past_infections(self, person)
            .iter()
            .any(|past| past.details == *variant);
        if has_it || had_it {
            0.0
        } else {
            1.0
        }
    }
}

impl TransmissionManager<Recurrent> for Context {}

fn infect_at(context: &mut Context, time: f64, person: PersonId, variant: Variant) {
    context.add_plan(time, move |ctx| {
        InfectionManager::<Recurrent>::assign_infectiousness_rate_fn(ctx, person, variant);
    });
}

#[test]
fn past_infections_hold_what_reinfections_replaced() {
    let (mut context, people) = strains_context(1, 3);
    let (reinfected, infected_once, never_infected) = (people[0], people[1], people[2]);
    infect_at(&mut context, 0.0, reinfected, Variant::Alpha);
    infect_at(&mut context, 0.0, infected_once, Variant::Alpha);
    // Replaces Alpha while it is still infectious.
    infect_at(&mut context, 2.0, reinfected, Variant::Beta);
    // Beta ran out at 2 + BETA_DURATION.
    infect_at(&mut context, 10.0, reinfected, Variant::Alpha);
    context.execute();

    assert_eq!(
        InfectionManager::<Recurrent>::past_infections(&context, reinfected),
        [
            PastInfection {
                time: 0.0,
                infectiousness_end: 2.0,
                details: Variant::Alpha
            },
            PastInfection {
                time: 2.0,
                infectiousness_end: 2.0 + BETA_DURATION,
                details: Variant::Beta
            },
        ]
    );
    assert_eq!(
        InfectionManager::<Recurrent>::infection_time(&context, reinfected),
        Some(10.0)
    );
    for (person, count) in [(reinfected, 3), (infected_once, 1), (never_infected, 0)] {
        assert_eq!(
            InfectionManager::<Recurrent>::infection_count(&context, person),
            count
        );
    }
    for person in [infected_once, never_infected] {
        assert!(InfectionManager::<Recurrent>::past_infections(&context, person).is_empty());
    }
}

#[test]
fn susceptibility_can_depend_on_past_infections() {
    let (mut context, people) = strains_context(1, 2);
    let (had_both, had_beta) = (people[0], people[1]);
    infect_at(&mut context, 0.0, had_both, Variant::Alpha);
    infect_at(&mut context, 1.0, had_both, Variant::Beta);
    infect_at(&mut context, 1.0, had_beta, Variant::Beta);
    context.execute();

    for (person, variant, expected) in [
        (had_both, Variant::Alpha, 0.0),
        (had_both, Variant::Beta, 0.0),
        (had_beta, Variant::Alpha, 1.0),
        (had_beta, Variant::Beta, 0.0),
    ] {
        assert_eq!(
            TransmissibilityExt::<Recurrent>::susceptibility(&context, person, None, &variant),
            expected
        );
    }
}

#[test]
fn a_reinfection_at_the_same_time_is_a_past_infection_of_no_length() {
    let (mut context, people) = sir_context(1, 1, 1.0, 10.0);
    let person = people[0];
    assert_eq!(
        InfectionManager::<Sir>::infection_count(&context, person),
        0
    );
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    assert_eq!(
        InfectionManager::<Sir>::infection_count(&context, person),
        2
    );
    assert_eq!(
        InfectionManager::<Sir>::past_infections(&context, person),
        [PastInfection {
            time: 0.0,
            infectiousness_end: 0.0,
            details: ()
        }]
    );
}

#[test]
fn the_loop_keeps_the_infection_a_reinfection_replaces() {
    const SECOND_WAVE: f64 = 200.0;
    let (mut context, people) = strains_context(7, 500);
    TransmissionManager::<Strains>::setup_transmission_loop(&mut context);
    TransmissionManager::<Strains>::seed_infections_with(&mut context, Person, 5, Variant::Alpha);
    context.add_plan(SECOND_WAVE, |ctx| {
        TransmissionManager::<Strains>::seed_infections_with(ctx, Person, 5, Variant::Beta);
    });
    context.execute();

    let mut reinfected = 0;
    for &person in &people {
        let past = InfectionManager::<Strains>::past_infections(&context, person);
        let infected = InfectionManager::<Strains>::infection_time(&context, person).is_some();
        assert_eq!(
            InfectionManager::<Strains>::infection_count(&context, person),
            past.len() + usize::from(infected)
        );
        // Beta is the only variant that infects someone a second time.
        if let [alpha] = past {
            reinfected += 1;
            assert_eq!(alpha.details, Variant::Alpha);
            assert_eq!(alpha.infectiousness_end, alpha.time + ALPHA_DURATION);
            assert!(alpha.infectiousness_end < SECOND_WAVE);
            assert_eq!(
                InfectionManager::<Strains>::infection_details(&context, person),
                Some(&Variant::Beta)
            );
        } else {
            assert!(past.is_empty());
        }
    }
    assert!(reinfected > 100, "only {reinfected} people were reinfected");
}

#[test]
fn modifier_kinds_added_at_run_time_key_their_own_modifiers() {
    define_modifier!(Mask);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());

    // As read from a parameters file.
    let interventions = [("ventilation", 0.8), ("testing", 0.5)];
    for (name, factor) in interventions {
        let kind = context.add_modifier_kind(name);
        InfectionManager::<Sir>::set_modifier(
            &mut context,
            person,
            kind,
            TransmissionModifier::new().infectiousness(factor),
        );
    }
    // A declared kind multiplies with them.
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        0.8 * 0.5 * 0.5
    );

    // Setting a kind again replaces only that kind.
    let testing = context.modifier_kind_by_name("testing").unwrap();
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        testing,
        TransmissionModifier::new().infectiousness(0.25),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        0.8 * 0.25 * 0.5
    );
    InfectionManager::<Sir>::remove_modifier(&mut context, person, testing);
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        0.8 * 0.5
    );

    assert_eq!(context.modifier_name(testing), "testing");
    assert_eq!(context.modifier_kind_by_name("absent"), None);
    let kinds = context.modifier_kinds();
    assert_eq!(kinds.len(), 2);
    assert_eq!(kinds[1], testing);
}

#[test]
fn kinds_declared_in_two_places_under_one_name_are_separate_modifiers() {
    mod vaccination {
        ixa::define_modifier!(pub Protection);
    }
    mod distancing {
        ixa::define_modifier!(pub Protection);
    }
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        vaccination::Protection,
        TransmissionModifier::new().susceptibility(0.5),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        distancing::Protection,
        TransmissionModifier::new().susceptibility(0.5),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility_multiplier(&context, person, &()),
        0.25
    );
    InfectionManager::<Sir>::remove_modifier(&mut context, person, distancing::Protection);
    assert_eq!(
        TransmissibilityExt::<Sir>::susceptibility_multiplier(&context, person, &()),
        0.5
    );
}

#[test]
fn a_time_windowed_modifier_of_a_run_time_kind_starts_and_ends() {
    let (mut context, people) = sir_context(1, 1, 1.0, 20.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    let antiviral = context.add_modifier_kind("antiviral");
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(2.0..4.0),
    );
    for (time, expected) in [(1.0, 1.0), (3.0, 0.25), (5.0, 1.0)] {
        context.add_plan(time, move |ctx| {
            assert_eq!(
                TransmissibilityExt::<Sir>::infectiousness_multiplier(ctx, person),
                expected
            );
        });
    }
    context.execute();
}

#[test]
#[should_panic(expected = "modifier kind ventilation already exists")]
fn adding_a_modifier_kind_with_a_taken_name_panics() {
    let mut context = Context::new();
    let _ = context.add_modifier_kind("ventilation");
    let _ = context.add_modifier_kind("ventilation");
}

#[test]
#[should_panic(expected = "was not added to this context")]
fn naming_a_modifier_kind_from_another_context_panics() {
    let mut other = Context::new();
    let kind = other.add_modifier_kind("ventilation");
    let context = Context::new();
    let _ = context.modifier_name(kind);
}

#[test]
fn a_person_and_the_population_can_each_have_a_modifier_of_one_kind() {
    define_modifier!(Masking);
    let (mut context, people) = sir_context(1, 1, 1.0, 5.0);
    let person = people[0];
    InfectionManager::<Sir>::assign_infectiousness_rate_fn(&mut context, person, ());
    InfectionManager::<Sir>::set_policy(
        &mut context,
        Masking,
        TransmissionModifier::new().infectiousness(0.5),
    );
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        Masking,
        TransmissionModifier::new().infectiousness(0.5),
    );
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        0.25
    );
    InfectionManager::<Sir>::remove_modifier(&mut context, person, Masking);
    assert_eq!(
        TransmissibilityExt::<Sir>::infectiousness_multiplier(&context, person),
        0.5
    );
}

#[test]
fn delayed_constant_rate_holds_transmission_until_after_latent_period() {
    const LATENT: f64 = 4.0;
    const INFECTIOUS: f64 = 3.0;
    const RATE: f64 = 2.0;

    struct Seir;
    impl InfectionManager<Seir> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            ConstantRateFn::new(RATE, INFECTIOUS)
                .with_delay(LATENT)
                .into()
        }
    }
    impl TransmissionManager<Seir> for Context {}

    let mut context = Context::new();
    context.init_random(42);
    let people: Vec<_> = (0..50)
        .map(|_| context.add_entity(Person).unwrap())
        .collect();
    let seed = people[0];
    TransmissionManager::<Seir>::setup_transmission_loop(&mut context);
    TransmissionManager::<Seir>::seed_infection(&mut context, seed);

    assert_eq!(
        InfectionManager::<Seir>::infectiousness_duration(&context, seed),
        Some(LATENT + INFECTIOUS)
    );
    assert_eq!(
        InfectionManager::<Seir>::infectiousness_end_time(&context, seed),
        Some(LATENT + INFECTIOUS)
    );

    // Check infectiousness rate before, during, and after the active window.
    for (t, expected) in [
        (0.0, 0.0),
        (2.0, 0.0),
        (LATENT, RATE),
        (5.5, RATE),
        (7.0, 0.0),
    ] {
        context.add_plan(t, move |ctx| {
            assert_eq!(
                InfectionManager::<Seir>::infectiousness_rate(ctx, seed),
                Some(expected)
            );
        });
    }

    context.execute();

    // Every secondary infection must occur at or after the seed's latent period,
    // and at least one transmission should occur given RATE * INFECTIOUS = 6.0.
    let secondary_times: Vec<f64> = people[1..]
        .iter()
        .filter_map(|&p| InfectionManager::<Seir>::infection_time(&context, p))
        .collect();
    assert!(
        !secondary_times.is_empty(),
        "expected secondary transmissions after latent period"
    );
    for t in secondary_times {
        assert!(
            t >= LATENT,
            "transmission at {t} occurred during the seed's latent period [0, {LATENT})"
        );
    }
}

#[test]
fn delayed_constant_rate_stays_under_forecast_at_step_boundary() {
    struct DelayedStepped;
    impl InfectionManager<DelayedStepped> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(
            &mut self,
            _person: PersonId,
            _details: &Self::Details,
        ) -> RateAssignment {
            ConstantRateFn::new(50.0, 1.0).with_delay(1.0).into()
        }
    }
    impl TransmissionManager<DelayedStepped> for Context {
        fn sample_contact(&self, _person: PersonId) -> Option<ContactAttempt<Person>> {
            None
        }
    }
    for seed in 0..20 {
        let mut context = Context::new();
        context.init_random(seed);
        let person = context.add_entity(Person).unwrap();
        TransmissionManager::<DelayedStepped>::setup_transmission_loop(&mut context);
        context.add_plan(100.3, move |ctx| {
            TransmissionManager::<DelayedStepped>::seed_infection(ctx, person);
        });
        context.execute();
    }
}

#[test]
#[should_panic(expected = "different model")]
fn modifier_handle_cannot_clear_another_models_modifier() {
    struct ModelAlpha;
    struct ModelBeta;

    impl InfectionManager<ModelAlpha> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    impl InfectionManager<ModelBeta> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    define_modifier!(SharedKind);

    let mut context = Context::new();
    let person = context.add_entity(Person).unwrap();

    let alpha_handle = InfectionManager::<ModelAlpha>::set_modifier(
        &mut context,
        person,
        SharedKind,
        TransmissionModifier::new().infectiousness(0.5),
    );
    let _beta_handle = InfectionManager::<ModelBeta>::set_modifier(
        &mut context,
        person,
        SharedKind,
        TransmissionModifier::new().infectiousness(0.25),
    );

    InfectionManager::<ModelBeta>::clear_modifier(&mut context, alpha_handle);
}

#[test]
#[should_panic(expected = "different model")]
fn policy_handle_cannot_clear_another_models_policy() {
    struct ModelAlpha;
    struct ModelBeta;

    impl InfectionManager<ModelAlpha> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    impl InfectionManager<ModelBeta> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    define_modifier!(SharedPolicy);

    let mut context = Context::new();
    let alpha_handle = InfectionManager::<ModelAlpha>::set_policy(
        &mut context,
        SharedPolicy,
        TransmissionModifier::new().infectiousness(0.5),
    );
    let _beta_handle = InfectionManager::<ModelBeta>::set_policy(
        &mut context,
        SharedPolicy,
        TransmissionModifier::new().infectiousness(0.25),
    );

    InfectionManager::<ModelBeta>::clear_policy(&mut context, alpha_handle);
}

#[test]
fn removing_high_infectiousness_modifier_preserves_model_forecast_and_rate() {
    #[derive(Default)]
    struct ForecastCheckState {
        accepted_attempts: usize,
    }

    define_data_plugin!(
        ForecastCheckPlugin,
        ForecastCheckState,
        ForecastCheckState::default()
    );
    define_modifier!(Cough);

    struct ForecastCheckModel;

    impl InfectionManager<ForecastCheckModel> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(2.0, 200.0).into()
        }

        fn base_susceptibility(&self, person: PersonId, infector: Option<PersonId>, _: &()) -> f64 {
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
            _: (),
            _: Option<()>,
        ) {
            if infector.is_some() {
                self.get_data_mut(ForecastCheckPlugin).accepted_attempts += 1;
                InfectionManager::<ForecastCheckModel>::set_infectiousness_rate_fn(
                    self,
                    infectee,
                    ConstantRateFn::new(0.0, 0.0),
                    (),
                );
            }
        }
    }

    impl TransmissionManager<ForecastCheckModel> for Context {
        fn evaluate_forecast(
            &self,
            person: PersonId,
            forecast: f64,
        ) -> Option<ContactAttempt<Person, (), ()>> {
            assert!(
                (forecast - 2.0).abs() < 1e-12,
                "evaluate_forecast should receive the model forecast 2.0, got {forecast}"
            );
            let total = InfectionManager::<ForecastCheckModel>::infectiousness_rate(self, person)?;
            if !TransmissionManager::<ForecastCheckModel>::accept_proposal(
                self, person, total, forecast,
            ) {
                return None;
            }
            TransmissionManager::<ForecastCheckModel>::sample_contact(self, person)
        }
    }

    let mut context = Context::new();
    context.init_random(99);
    let infector = context.add_entity(Person).unwrap();
    let _target = context.add_entity(Person).unwrap();

    // Schedule proposals at bound = 3.0, then clear the modifier before they fire.
    InfectionManager::<ForecastCheckModel>::set_modifier(
        &mut context,
        infector,
        Cough,
        TransmissionModifier::new().infectiousness(3.0),
    );
    TransmissionManager::<ForecastCheckModel>::setup_transmission_loop(&mut context);
    TransmissionManager::<ForecastCheckModel>::seed_infection(&mut context, infector);
    context.add_plan(0.01, move |ctx| {
        InfectionManager::<ForecastCheckModel>::remove_modifier(ctx, infector, Cough);
    });
    context.execute();

    // Expected attempts over ~200 days at rate 2.0 is ~400 (unthinned 3x would be ~1200).
    let attempts = context.get_data(ForecastCheckPlugin).accepted_attempts;
    assert!(
        (300..=500).contains(&attempts),
        "expected ~400 attempts after clearing 3x modifier, got {attempts}"
    );
}

#[test]
fn active_modifiers_exposes_resolved_groups_deterministically() {
    use ixa::core_epi::{ActiveModifiers, Combine};
    use ixa::define_modifier_group;

    define_modifier_group!(MaskingGroup, Combine::HighestPriority);
    define_modifier!(CountyMask);
    define_modifier!(DistrictMask);
    define_modifier!(Antiviral);

    struct GroupCombinerModel;

    impl InfectionManager<GroupCombinerModel> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }

        fn combine_infectiousness_modifiers(
            &self,
            _person: PersonId,
            active: &ActiveModifiers,
        ) -> f64 {
            assert!(active.contains_group(MaskingGroup));
            assert!(!active.contains(CountyMask));
            assert!(!active.contains(DistrictMask));
            assert!(active.contains(Antiviral));
            let masking = active.get_group(MaskingGroup).unwrap();
            let antiviral = active.get(Antiviral).unwrap();
            assert!((masking - 0.4).abs() < 1e-12);
            assert!((antiviral - 0.5).abs() < 1e-12);
            masking * antiviral
        }
    }

    let mut context = Context::new();
    let person = context.add_entity(Person).unwrap();

    InfectionManager::<GroupCombinerModel>::set_policy(
        &mut context,
        CountyMask,
        TransmissionModifier::new()
            .group(MaskingGroup)
            .priority(1)
            .infectiousness(0.6),
    );
    InfectionManager::<GroupCombinerModel>::set_policy(
        &mut context,
        DistrictMask,
        TransmissionModifier::new()
            .group(MaskingGroup)
            .priority(2)
            .infectiousness(0.4),
    );
    InfectionManager::<GroupCombinerModel>::set_modifier(
        &mut context,
        person,
        Antiviral,
        TransmissionModifier::new().infectiousness(0.5),
    );

    let combined =
        TransmissibilityExt::<GroupCombinerModel>::infectiousness_multiplier(&context, person);
    assert!((combined - 0.2).abs() < 1e-12);
}

#[test]
#[should_panic(expected = "infectiousness modifier must return finite values in [0, 1]")]
fn infectiousness_fn_above_one_panics_even_with_other_modifiers() {
    struct CheckedFnModel;

    impl InfectionManager<CheckedFnModel> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    define_modifier!(Mask);
    define_modifier!(BadFn);

    let mut context = Context::new();
    let person = context.add_entity(Person).unwrap();

    InfectionManager::<CheckedFnModel>::set_modifier(
        &mut context,
        person,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    InfectionManager::<CheckedFnModel>::set_modifier(
        &mut context,
        person,
        BadFn,
        TransmissionModifier::new().infectiousness_fn(|_, _, _| 1.5),
    );

    let _ = TransmissibilityExt::<CheckedFnModel>::infectiousness_multiplier(&context, person);
}

#[test]
fn transmission_modifier_when_property_tracks_stored_derived_and_chained_predicates() {
    #[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
    enum Venue {
        Home,
        School,
    }

    struct PropPolicyModel;

    impl InfectionManager<PropPolicyModel> for Context {
        type Entity = Person;
        type Details = ();
        type Place = Venue;

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    define_property!(struct Masked(bool), Person, default_const = Masked(false));
    define_property!(struct AgeYears(u8), Person, default_const = AgeYears(30));
    define_derived_property!(
        struct IsChild(bool),
        Person,
        [AgeYears],
        |age| IsChild(age.0 < 18)
    );
    define_modifier!(MaskPolicy);
    define_modifier!(ChildSchoolPolicy);

    let mut context = Context::new();
    let adult = context.add_entity(with!(Person, AgeYears(35))).unwrap();
    let child = context.add_entity(with!(Person, AgeYears(10))).unwrap();

    // Stored property predicate on a policy.
    InfectionManager::<PropPolicyModel>::set_policy(
        &mut context,
        MaskPolicy,
        TransmissionModifier::new()
            .infectiousness(0.5)
            .when_property(|masked: Masked| masked.0),
    );

    // Derived property chained with .when and .when_place.
    InfectionManager::<PropPolicyModel>::set_policy(
        &mut context,
        ChildSchoolPolicy,
        TransmissionModifier::new()
            .susceptibility(0.25)
            .when_property(|is_child: IsChild| is_child.0)
            .when(|ctx, person| ctx.get_property::<Person, AgeYears>(person).0 >= 5)
            .when_place(|_ctx, _person, place| *place == Venue::School),
    );

    assert!(
        (TransmissibilityExt::<PropPolicyModel>::infectiousness_multiplier(&context, adult) - 1.0)
            .abs()
            < 1e-12
    );

    context.set_property(adult, Masked(true));
    assert!(
        (TransmissibilityExt::<PropPolicyModel>::infectiousness_multiplier(&context, adult) - 0.5)
            .abs()
            < 1e-12
    );

    // ChildSchoolPolicy matches child at School, not at Home, and not adult at School.
    assert!(
        (TransmissibilityExt::<PropPolicyModel>::susceptibility_multiplier_at(
            &context,
            child,
            &(),
            &Venue::School
        ) - 0.25)
            .abs()
            < 1e-12
    );
    assert!(
        (TransmissibilityExt::<PropPolicyModel>::susceptibility_multiplier_at(
            &context,
            child,
            &(),
            &Venue::Home
        ) - 1.0)
            .abs()
            < 1e-12
    );
    assert!(
        (TransmissibilityExt::<PropPolicyModel>::susceptibility_multiplier_at(
            &context,
            adult,
            &(),
            &Venue::School
        ) - 1.0)
            .abs()
            < 1e-12
    );

    // Updating the underlying AgeYears updates IsChild and disables the policy.
    context.set_property(child, AgeYears(18));
    assert!(
        (TransmissibilityExt::<PropPolicyModel>::susceptibility_multiplier_at(
            &context,
            child,
            &(),
            &Venue::School
        ) - 1.0)
            .abs()
            < 1e-12
    );
}

#[test]
fn clear_all_modifiers_wipes_only_target_kind_across_people() {
    struct BulkClearModel;

    impl InfectionManager<BulkClearModel> for Context {
        type Entity = Person;
        type Details = ();
        type Place = ();

        fn draw_infectiousness_rate_fn(&mut self, _: PersonId, _: &()) -> RateAssignment {
            ConstantRateFn::new(1.0, 5.0).into()
        }
    }

    define_modifier!(Mask);
    define_modifier!(Vaccine);

    let mut context = Context::new();
    let alice = context.add_entity(Person).unwrap();
    let bob = context.add_entity(Person).unwrap();

    InfectionManager::<BulkClearModel>::set_modifier(
        &mut context,
        alice,
        Mask,
        TransmissionModifier::new().infectiousness(0.5),
    );
    InfectionManager::<BulkClearModel>::set_modifier(
        &mut context,
        alice,
        Vaccine,
        TransmissionModifier::new().susceptibility(0.25),
    );
    InfectionManager::<BulkClearModel>::set_modifier(
        &mut context,
        bob,
        Mask,
        TransmissionModifier::new().infectiousness(0.4),
    );

    InfectionManager::<BulkClearModel>::clear_all_modifiers(&mut context, Mask);

    assert!(
        (TransmissibilityExt::<BulkClearModel>::infectiousness_multiplier(&context, alice) - 1.0)
            .abs()
            < 1e-12
    );
    assert!(
        (TransmissibilityExt::<BulkClearModel>::infectiousness_multiplier(&context, bob) - 1.0)
            .abs()
            < 1e-12
    );
    assert!(
        (TransmissibilityExt::<BulkClearModel>::susceptibility_multiplier(&context, alice, &())
            - 0.25)
            .abs()
            < 1e-12
    );
}

#[test]
fn transmission_modifier_clock_time_accepts_calendar_dates_weeks_and_days() {
    use ixa::calendar::{Date, Day, Week, WeekSystem};

    define_modifier!(DateMask);
    define_modifier!(WeekMandate);
    define_modifier!(MixedDayWindow);

    let (mut context, people) = sir_context(1, 1, 1.0, 100.0);
    let person = people[0];
    context.set_start_date(Date::new(2026, 3, 1).unwrap());
    context.set_week_system(WeekSystem::Iso);

    // Inclusive Date window: Mar 5..=Mar 6 -> [4.0, 6.0).
    let mar_5 = Date::new(2026, 3, 5).unwrap();
    let mar_6 = Date::new(2026, 3, 6).unwrap();
    InfectionManager::<Sir>::set_modifier(
        &mut context,
        person,
        DateMask,
        TransmissionModifier::new()
            .susceptibility(0.5)
            .clock_time(mar_5..=mar_6),
    );

    // Exclusive Date window via Day mixed with Week: Mar 10..W12 -> [9.0, 15.0).
    let mar_10 = Day::CalendarDate(Date::new(2026, 3, 10).unwrap());
    let w12 = Week::new(2026, 12).unwrap();
    InfectionManager::<Sir>::set_policy(
        &mut context,
        MixedDayWindow,
        TransmissionModifier::new()
            .susceptibility(0.25)
            .clock_time(mar_10..Day::CalendarWeek(w12)),
    );

    // Inclusive Week window: W12..=W12 -> [15.0, 22.0).
    InfectionManager::<Sir>::set_policy(
        &mut context,
        WeekMandate,
        TransmissionModifier::new()
            .susceptibility(0.4)
            .clock_time(w12..=w12),
    );

    for (time, expected) in [
        (3.9, 1.0),
        (4.0, 0.5),
        (5.9, 0.5),
        (6.0, 1.0),
        (9.0, 0.25),
        (14.9, 0.25),
        (15.0, 0.4),
        (21.9, 0.4),
        (22.0, 1.0),
    ] {
        context.add_plan(time, move |ctx| {
            let actual = TransmissibilityExt::<Sir>::susceptibility_multiplier(ctx, person, &());
            assert!(
                (actual - expected).abs() < 1e-12,
                "at time {time}: got {actual}, expected {expected}"
            );
        });
    }
    context.execute();
}
