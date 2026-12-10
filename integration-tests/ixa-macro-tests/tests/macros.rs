#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use ixa::prelude::*;
    use ixa::{HashSet, IxaEvent};
    use serde::{Deserialize, Serialize};

    struct CountingF64 {
        value: f64,
        conversions: Rc<Cell<usize>>,
    }

    impl CountingF64 {
        fn new(value: f64, conversions: Rc<Cell<usize>>) -> Self {
            Self { value, conversions }
        }
    }

    impl From<CountingF64> for f64 {
        fn from(value: CountingF64) -> Self {
            value.conversions.set(value.conversions.get() + 1);
            value.value
        }
    }

    define_entity!(Person);

    // Test entity property / derived / multi-property macros
    define_property!(struct TestPropU32(u32), Person);
    define_property!(struct TestPropU32b(u32), Person);
    define_property!(struct MacroAge(u8), Person, default_const = MacroAge(0));
    define_property!(
        struct MacroHighRisk(bool),
        Person,
        default_const = MacroHighRisk(false)
    );
    define_property!(
        enum MacroInfectionStatus {
            Susceptible,
            Infected,
            Recovered,
        },
        Person,
        default_const = MacroInfectionStatus::Susceptible
    );
    define_property!(
        struct TestPropDefault(u32),
        Person,
        default_const = TestPropDefault(7u32)
    );
    define_property!(
        struct TestPropOpt(Option<u8>),
        Person,
        default_const = TestPropOpt(None)
    );

    // Float-valued properties: `define_property!` derives `EqHash`, so these are indexable.
    define_property!(struct TestFloat(f64), Person, default_const = TestFloat(0.0));
    define_property!(
        struct TestFloatPair {
            weight: f64,
            dose: u8,
        },
        Person,
        default_const = TestFloatPair {
            weight: 0.0,
            dose: 0
        }
    );

    // A float-valued type declared by hand derives `EqHash` itself.
    #[derive(Debug, Clone, Copy, EqHash, Serialize, Deserialize)]
    struct ManualFloat(f64);
    impl_property!(ManualFloat, Person, default_const = ManualFloat(0.0));

    define_derived_property!(
        struct DerivedFloat(f64),
        Person,
        [TestPropU32],
        |v| DerivedFloat(v.0 as f64)
    );

    #[derive(Debug, Clone, Copy, EqHash, Serialize, Deserialize)]
    struct ManualDerivedFloat(f64);
    ixa::impl_derived_property!(ManualDerivedFloat, Person, [TestPropU32], |v| {
        ManualDerivedFloat(v.0 as f64)
    });

    // Test derived property macro
    define_derived_property!(struct DerivedProp(pub u32), Person, [TestPropU32], |v| {
        let v: TestPropU32 = v;
        DerivedProp(v.0 + 1)
    });

    type MultiProp = (TestPropU32, TestPropU32b);
    define_multi_property!(Person, (TestPropU32, TestPropU32b));

    // Test global property macro
    define_global_property!(TestGlobal, u32);

    // Test network macro
    define_network!(TestNetwork, Person, layers = { Home, Work }, data = u8);
    define_network!(
        UndirectedTestNetwork,
        Person,
        layers = { Main, Casual },
        data = u8,
        undirected
    );

    // Test report macro
    #[derive(Serialize, Deserialize)]
    struct SampleR {
        x: u32,
    }
    define_report!(SampleR);

    // Test data plugin macro (simple container)
    define_data_plugin!(TestDataPlugin, Vec<u8>, vec![1u8, 2u8]);

    // Test rng macro
    define_rng!(TestRngId);

    #[derive(ixa::IxaEvent)]
    struct PreludeTestEvent;

    #[test]
    fn prelude_exports_cancellation_ids() {
        let _: Option<PlanId> = None;
        let _: Option<EventListenerId<PreludeTestEvent>> = None;
    }

    fn as_context(context: &mut Context) -> &mut Context {
        context
    }

    fn macro_named_value_change_handler<C>(_context: &mut Context, _counter: &mut C) {}

    fn record_sum(
        context: &mut Context,
        records: Rc<RefCell<Vec<(f64, u32)>>>,
        arg1: u32,
        arg2: u32,
        arg3: u32,
    ) {
        records
            .borrow_mut()
            .push((context.get_current_time(), arg1 + arg2 + arg3));
    }

    fn record_current_time(context: &mut Context, records: Rc<RefCell<Vec<f64>>>) {
        records.borrow_mut().push(context.get_current_time());
    }

    fn passthrough_context(context: &mut Context) -> &mut Context {
        context
    }

    #[test]
    fn compile_and_run_macros() {
        let mut ctx = Context::new();

        // Check global property registration works (add and set)
        ctx.set_global_property_value(TestGlobal, 42u32).unwrap();
        let v = *ctx.get_global_property_value(TestGlobal).unwrap();
        assert_eq!(v, 42u32);

        // Entity properties: add a Person with TestPropU32
        let pid: EntityId<Person> = ctx
            .add_entity(with!(
                Person,
                TestPropU32(10u32),
                TestPropU32b(20u32),
                TestPropOpt(Some(3u8)),
            ))
            .unwrap();
        let val: TestPropU32 = ctx.get_property(pid);
        assert_eq!(val.0, 10u32);
        // Verify default property value is set for TestPropDefault
        let default_val: TestPropDefault = ctx.get_property(pid);
        assert_eq!(default_val.0, 7u32);

        // Float-valued properties behave as hash keys, whether declared by the macro or by hand.
        let mut floats = HashSet::default();
        floats.insert(ctx.get_property::<_, TestFloat>(pid));
        assert!(floats.contains(&TestFloat(0.0)));
        assert!(floats.contains(&TestFloat(-0.0)));

        let mut float_pairs = HashSet::default();
        float_pairs.insert(ctx.get_property::<_, TestFloatPair>(pid));
        assert!(float_pairs.contains(&TestFloatPair {
            weight: 0.0,
            dose: 0
        }));

        let mut manual_float = HashSet::default();
        manual_float.insert(ctx.get_property::<_, ManualFloat>(pid));
        assert!(manual_float.contains(&ManualFloat(0.0)));

        // Derived property should compute from TestPropU32
        let d: DerivedProp = ctx.get_property(pid);
        assert_eq!(d.0, 11u32);

        let mut derived_float = HashSet::default();
        derived_float.insert(ctx.get_property::<_, DerivedFloat>(pid));
        assert!(derived_float.contains(&DerivedFloat(10.0)));

        let mut manual_derived_float = HashSet::default();
        manual_derived_float.insert(ctx.get_property::<_, ManualDerivedFloat>(pid));
        assert!(manual_derived_float.contains(&ManualDerivedFloat(10.0)));

        // Multi-property - basic sanity.
        let multi = (TestPropU32(10u32), TestPropU32b(20u32));
        let disp = <MultiProp as Property<Person>>::get_display(&multi);
        assert!(disp.contains("10"));

        // Network: create two people and add an edge in one layer of TestNetwork
        let p1 = ctx
            .add_entity(with!(Person, TestPropU32(1u32), TestPropU32b(1u32)))
            .unwrap();
        let p2 = ctx
            .add_entity(with!(Person, TestPropU32(2u32), TestPropU32b(2u32)))
            .unwrap();
        ctx.add_edge(TestNetwork::Home, p1, p2, 7u8).unwrap();
        let e = ctx.get_edge(TestNetwork::Home, p1, p2).unwrap();
        assert_eq!(e.data, 7);
        assert!(ctx.get_edge(TestNetwork::Work, p1, p2).is_none());
        // Now remove the edge and ensure it's gone
        assert!(ctx.remove_edge(TestNetwork::Home, p1, p2).is_some());
        assert!(ctx.get_edge(TestNetwork::Home, p1, p2).is_none());

        // Undirected network: adds, updates, and removes both directions per layer.
        ctx.add_edge(UndirectedTestNetwork::Main, p1, p2, 1u8)
            .unwrap();
        ctx.add_edge(UndirectedTestNetwork::Casual, p1, p2, 2u8)
            .unwrap();
        assert_eq!(
            ctx.get_edge(UndirectedTestNetwork::Main, p2, p1)
                .unwrap()
                .data,
            1
        );
        assert_eq!(ctx.get_edge_count(UndirectedTestNetwork::Main), 1);
        assert_eq!(ctx.get_layer(UndirectedTestNetwork::Main).iter().count(), 1);

        // Updating Main changes both directions in Main and leaves Casual untouched.
        assert_eq!(
            ctx.add_or_update_edge(UndirectedTestNetwork::Main, p2, p1, 3u8)
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            ctx.get_edge(UndirectedTestNetwork::Main, p1, p2)
                .unwrap()
                .data,
            3
        );
        assert_eq!(
            ctx.get_edge(UndirectedTestNetwork::Main, p2, p1)
                .unwrap()
                .data,
            3
        );
        assert_eq!(
            ctx.get_edge(UndirectedTestNetwork::Casual, p1, p2)
                .unwrap()
                .data,
            2
        );

        // Removing from Main removes both directions there and leaves Casual intact.
        assert!(ctx
            .remove_edge(UndirectedTestNetwork::Main, p2, p1)
            .is_some());
        assert_eq!(ctx.get_edge_count(UndirectedTestNetwork::Main), 0);
        assert_eq!(ctx.get_edge_count(UndirectedTestNetwork::Casual), 1);
        assert_eq!(
            ctx.get_edge(UndirectedTestNetwork::Casual, p2, p1)
                .unwrap()
                .data,
            2
        );

        // Data plugin access
        let data: &Vec<u8> = ctx.get_data(TestDataPlugin);
        assert_eq!(data.len(), 2);

        // RNG macro: initialize random subsystem and sample to ensure macro-generated types work
        ctx.init_random(42);
        let _ = ctx.sample(TestRngId, |_rng| 1u32);

        // Report: write into a temp directory so existing files don't interfere
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().to_path_buf();
        let opts = ctx.report_options();
        opts.directory(path.clone());
        opts.overwrite(true);

        ctx.add_report::<SampleR>("sample_report").unwrap();
        ctx.send_report(SampleR { x: 5 });

        // Flush the writer so data is on disk, then verify CSV file exists and contains the sample row
        let mut writer = ctx.get_writer(std::any::TypeId::of::<SampleR>());
        writer.flush().unwrap();

        let file_path = path.join("sample_report.csv");
        let contents = std::fs::read_to_string(&file_path).unwrap();
        assert!(!contents.is_empty());
        assert!(contents.contains("5"));

        // assert_almost_eq macro usage
        let a = 1.0f64;
        let b = 1.0f64 + 1e-12;
        ixa::assert_almost_eq!(a, b, 1e-10);
    }

    #[test]
    fn track_periodic_value_change_counts_macro_forms() {
        let mut ctx = Context::new();

        let omitted_strata = Rc::new(RefCell::new(Vec::<usize>::new()));
        let empty_strata = Rc::new(RefCell::new(Vec::<usize>::new()));
        let singleton_strata = Rc::new(RefCell::new(Vec::<usize>::new()));
        let multiple_strata = Rc::new(RefCell::new(Vec::<usize>::new()));

        let omitted_strata_clone = omitted_strata.clone();
        track_periodic_value_change_counts!(
            as_context(&mut ctx),
            Person,
            MacroInfectionStatus,
            0.5 + 0.5,
            move |_context, counter| {
                omitted_strata_clone
                    .borrow_mut()
                    .push(counter.get_count((), MacroInfectionStatus::Infected));
            },
        );

        let empty_strata_clone = empty_strata.clone();
        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            [],
            1.0,
            move |_context, counter| {
                empty_strata_clone
                    .borrow_mut()
                    .push(counter.get_count((), MacroInfectionStatus::Infected));
            },
        );

        let singleton_strata_clone = singleton_strata.clone();
        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            [MacroAge],
            1.0,
            move |_context, counter| {
                singleton_strata_clone
                    .borrow_mut()
                    .push(counter.get_count((MacroAge(10),), MacroInfectionStatus::Infected));
            },
        );

        let multiple_strata_clone = multiple_strata.clone();
        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            [MacroAge, MacroHighRisk],
            1.0,
            move |_context, counter| {
                multiple_strata_clone.borrow_mut().push(counter.get_count(
                    (MacroAge(10), MacroHighRisk(true)),
                    MacroInfectionStatus::Infected,
                ));
            },
        );

        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            [],
            1.0,
            |_context, counter| {
                let _ = counter.get_count((), MacroInfectionStatus::Infected);
            },
        );

        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            [MacroAge],
            1.0,
            macro_named_value_change_handler,
        );

        let period_conversions = Rc::new(Cell::new(0));
        track_periodic_value_change_counts!(
            ctx,
            Person,
            MacroInfectionStatus,
            CountingF64::new(1.0, Rc::clone(&period_conversions)),
            |_context, _counter| {},
        );
        assert_eq!(period_conversions.get(), 1);

        let person = ctx
            .add_entity(with!(
                Person,
                TestPropU32(1),
                TestPropU32b(2),
                MacroAge(10),
                MacroHighRisk(true),
                MacroInfectionStatus::Susceptible,
            ))
            .unwrap();

        ctx.add_plan(0.5, move |context| {
            context.set_property(person, MacroInfectionStatus::Infected);
        });
        ctx.add_plan(1.1, Context::shutdown);

        ctx.execute();

        assert_eq!(*omitted_strata.borrow(), vec![0, 1]);
        assert_eq!(*empty_strata.borrow(), vec![0, 1]);
        assert_eq!(*singleton_strata.borrow(), vec![0, 1]);
        assert_eq!(*multiple_strata.borrow(), vec![0, 1]);
    }

    #[test]
    fn schedule_relative_accepts_function_name_with_arguments() {
        let mut context = Context::new();
        let records = Rc::new(RefCell::new(Vec::new()));
        let observed_records = records.clone();

        schedule_relative!(&mut context, 2.5, record_sum, records, 1, 2, 3);

        context.execute();
        assert_eq!(*observed_records.borrow(), vec![(2.5, 6)]);
    }

    #[test]
    fn schedule_relative_accepts_closure_action() {
        let mut context = Context::new();
        let records = Rc::new(RefCell::new(Vec::new()));
        let observed_records = records.clone();

        schedule_relative!(
            &mut context,
            1.25,
            |context: &mut Context, records: Rc<RefCell<Vec<(f64, u32)>>>, value: u32| {
                records
                    .borrow_mut()
                    .push((context.get_current_time(), value));
            },
            records,
            42
        );

        context.execute();
        assert_eq!(*observed_records.borrow(), vec![(1.25, 42)]);
    }

    #[test]
    fn schedule_relative_accepts_context_expression_and_no_action_arguments() {
        let mut context = Context::new();
        let records = Rc::new(RefCell::new(Vec::new()));
        let observed_records = records.clone();

        schedule_relative!(
            passthrough_context(&mut context),
            0.75,
            record_current_time,
            records
        );
        schedule_relative!(passthrough_context(&mut context), 1.5, Context::shutdown);

        context.execute();
        assert_eq!(*observed_records.borrow(), vec![0.75]);
    }

    #[test]
    fn schedule_relative_converts_wrapped_delay_once() {
        let mut context = Context::new();
        let conversions = Rc::new(Cell::new(0));
        let records = Rc::new(RefCell::new(Vec::new()));
        let observed_records = Rc::clone(&records);

        schedule_relative!(
            &mut context,
            CountingF64::new(1.25, Rc::clone(&conversions)),
            record_current_time,
            records
        );

        context.execute();
        assert_eq!(conversions.get(), 1);
        assert_eq!(*observed_records.borrow(), vec![1.25]);
    }
}
