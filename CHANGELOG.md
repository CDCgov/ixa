# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [6.0.0](https://github.com/CDCgov/ixa/compare/ixa-v5.1.0...ixa-v6.0.0) - 2026-12-28

### Added

- add undirected networks ([#1125](https://github.com/CDCgov/ixa/pull/1125))
- random network generation ([#1129](https://github.com/CDCgov/ixa/pull/1129))
- [**breaking**] replace run_with_args with IxaArgs and Context::from_args ([#1130](https://github.com/CDCgov/ixa/pull/1130))
- add calendar, triggers, and profiling to PluginContext ([#1127](https://github.com/CDCgov/ixa/pull/1127))
- add ConstantRateFn::with_delay for latent periods ([#1124](https://github.com/CDCgov/ixa/pull/1124))

### Fixed

- fetch setup template files from matching release tag

### Other

- update approx requirement from ^0.5.1 to ^0.7.0 ([#1147](https://github.com/CDCgov/ixa/pull/1147))
- bump release-plz/action from 0.5.148 to 0.5.149 ([#1146](https://github.com/CDCgov/ixa/pull/1146))
- bump rust-toolchain from 1.99.1 to 1.100.1 ([#1135](https://github.com/CDCgov/ixa/pull/1135))
- Simulation execution and shutdown chapter of The Ixa Book ([#1148](https://github.com/CDCgov/ixa/pull/1148))
- fail docs build on rustdoc and mdbook warnings ([#1143](https://github.com/CDCgov/ixa/pull/1143))
- test setup script branch flow against main
- bump actions/create-github-app-token from 3.3.0 to 3.4.0 ([#1126](https://github.com/CDCgov/ixa/pull/1126))
- rebuild the first model on core_epi with a parameters file ([#1132](https://github.com/CDCgov/ixa/pull/1132))
- speed up plan queue ([#1133](https://github.com/CDCgov/ixa/pull/1133))
- optimize RNG lookup, sample_weighted, and reservoir counting ([#1134](https://github.com/CDCgov/ixa/pull/1134))
- speed up EmpiricalRateFn lookups with a guide table ([#1121](https://github.com/CDCgov/ixa/pull/1121))

## [5.1.0](https://github.com/CDCgov/ixa/compare/ixa-v5.0.0...ixa-v5.1.0) - 2026-11-21

### Added

- add bidi edge updates and make clear_layer scale with edges ([#1110](https://github.com/CDCgov/ixa/pull/1110))
- add network layer views, edge counts and EntityId ordering ([#1109](https://github.com/CDCgov/ixa/pull/1109))
- add add_edges_bidi and make bulk edge inserts atomic ([#1108](https://github.com/CDCgov/ixa/pull/1108))

### Other

- store each network as its own data plugin ([#1111](https://github.com/CDCgov/ixa/pull/1111))
- skip type name lookups on network reads ([#1107](https://github.com/CDCgov/ixa/pull/1107))

## [5.0.0](https://github.com/CDCgov/ixa/compare/ixa-v4.1.0...ixa-v5.0.0) - 2026-11-21

### Added

- add core_epi module ([#1104](https://github.com/CDCgov/ixa/pull/1104))
- return None from sample_edge_weighted when no weight is positive ([#1103](https://github.com/CDCgov/ixa/pull/1103))
- add add_or_update_edge to set or insert an edge's data ([#1102](https://github.com/CDCgov/ixa/pull/1102))
- [**breaking**] derive EqHash for properties so floats need no wrapper type ([#1098](https://github.com/CDCgov/ixa/pull/1098))
- layered networks with define_network replacing edge types  ([#1089](https://github.com/CDCgov/ixa/pull/1089))

### Other

- order plans by a single integer key ([#1105](https://github.com/CDCgov/ixa/pull/1105))
- bump release-plz/action from 0.5.142 to 0.5.148 ([#1095](https://github.com/CDCgov/ixa/pull/1095))
- bump rust-toolchain from 1.98.1 to 1.99.1 ([#1088](https://github.com/CDCgov/ixa/pull/1088))
- *(deps-dev)* bump follow-redirects ([#1090](https://github.com/CDCgov/ixa/pull/1090))
- *(deps)* bump qs in /integration-tests/ixa-wasm-tests ([#1097](https://github.com/CDCgov/ixa/pull/1097))

### Migrating

- **Float properties work without a wrapper.** `define_property!` and
  `define_derived_property!` now derive `ixa::EqHash`, which implements `PartialEq`, `Eq` and
  `Hash` with floats compared by value (`NaN` equals itself, `-0.0` equals `0.0`), so
  `define_property!(struct Weight(f64), Person)` compiles and can be indexed. To migrate:
  - Remove `impl_eq_hash = ...` arguments, and any hand-written `PartialEq`, `Eq` or `Hash`
    impls on macro-declared types, which now conflict.
  - On types you declare yourself, replace `#[derive(PartialEq, Eq, Hash)]` with
    `#[derive(ixa::EqHash)]` if they hold floats.
  - If you used `impl_eq_hash = neither` because a field type is only `PartialEq`, give that type
    `Eq` and `Hash` too (`EqHash` if it holds floats). To keep a property `PartialEq`-only,
    declare it by hand and use `impl_property!`.
  - If your model depends on the sign of a zero: `-0.0` now equals `0.0`, and Ixa does not store
    a value that equals the property's default. Setting `Weight(-0.0)` on a property whose
    default is `Weight(0.0)` can therefore read back as `Weight(0.0)`. With
    `impl_eq_hash = both` the two were different values and `-0.0` was kept.
  - A constant of a struct property type can no longer be a `match` pattern, because the type
    no longer has the std `PartialEq` derive: write `value if value == ADULT` instead of
    `ADULT`. Enums declared with `define_property!` are unaffected.
  - The fields of a named-field struct declared with `define_derived_property!` are now always
    `pub`, as with `define_property!`; a written visibility was kept before.
- **Removed** `impl_property_eq!`, `impl_property_hash!` and `impl_property_eq_hash!` (each now
  fails with an error pointing at `EqHash`), the `ixa::rkyv` re-export and dependency, and
  `ixa::hashing::HasherWriter` / `EqualityBufferWriter`.

### Added

- `ixa::EqHash` derive: `PartialEq`, `Eq` and `Hash` for a property type, with floats (and
  `Option`s, arrays and tuples of them) compared by value.

### Changed

- `sample_edge_weighted` returns `None` when no edge has a positive weight, instead of
  panicking, and draws no random number in that case. Negative, non-finite and overflowing
  weights still panic.

## [4.1.0](https://github.com/CDCgov/ixa/compare/ixa-v4.0.0...ixa-v4.1.0) - 2026-11-05

### Added

- re-export log_enabled and Level from the log crate ([#1093](https://github.com/CDCgov/ixa/pull/1093))

## [4.0.0](https://github.com/CDCgov/ixa/compare/ixa-v3.1.0...ixa-v4.0.0) - 2026-10-26

### Migrating from 3.x

Most models need no changes. Check for:

- **`PropertyInitializedEvent` now fires for every subscribed property**, including defaults and
  derived properties, not just values passed to `add_entity`. If you subscribe to it (or use a
  `PropertyValueCountTrigger`) on a derived property that reads a global property, set the
  global before creating entities.
- **`IxaError` has new population variants**, so an exhaustive `match` on it needs a new arm.
- **The `web-sys` cargo feature is removed.** Drop it from your `features` list.
- **Minimum Rust version is 1.90.**
- **Execution statistics are no longer logged when printing is off** (`--no-stats`, or running
  a `Context` without the runner).
- Rarely used internals are no longer public: `Entity::as_any`, `BxEntity`,
  `Property::dependents`, the `PropertyList` methods, and the `entity_store` / `property_store`
  modules.

### Added

- Calendar dates in parameters: the `#[calendar]` attribute lets day fields be written as
  numbers, durations with units (`2w`, `1w 2d`, `36h`), `YYYY-MM-DD` dates or ISO / MMWR
  `YYYY-Www` weeks (dates and weeks are converted using a start date). `ContextCalendarExt`
  stores the start date and week system for reports. See the [calendar dates](https://ixa.rs/book/topics/calendar-dates.html)
  book topic.
- Whole population persistence with `Context::save_population` and `Context::from_population`
  ([#1065](https://github.com/CDCgov/ixa/pull/1065)). Properties need serde to be saved; one
  with a default can opt out with `persist = false` and loads as that default.
- `output!` macro for user-facing output on native and Wasm targets
  ([#1056](https://github.com/CDCgov/ixa/pull/1056))

### Changed

- `PropertyInitializedEvent` is emitted for every subscribed property, including defaults and
  derived properties
- `PropertyValueCountTrigger` counts from `PropertyInitializedEvent` and
  `PropertyChangeEvent` instead of reading live values
- Refactor entity/property storage and registration into a single schema registry
  ([#1062](https://github.com/CDCgov/ixa/pull/1062))
- Remove obsolete `Entity` type erasure ([#1063](https://github.com/CDCgov/ixa/pull/1063))
- Filter indexed queries with a bitmap instead of hashing every candidate

### Fixed

- `PropertyValueCountTrigger` no longer double counts a value changed in the same tick the
  entity was created
- Unsubscribing an event handler preserves the order of the remaining handlers

### Other

- bump rust-toolchain from 1.97.1 to 1.98.0 ([#1053](https://github.com/CDCgov/ixa/pull/1053))
- dependency and CI updates
  ([#1055](https://github.com/CDCgov/ixa/pull/1055), [#1057](https://github.com/CDCgov/ixa/pull/1057),
  [#1064](https://github.com/CDCgov/ixa/pull/1064))

## [3.1.0](https://github.com/CDCgov/ixa/compare/ixa-v3.0.0...ixa-v3.1.0) - 2026-08-24

### Added

- Emit `PropertyInitializedEvent` in `add_event` ([#1025](https://github.com/CDCgov/ixa/pull/1025))
- Add query profiling feature ([#1033](https://github.com/CDCgov/ixa/pull/1033))

## [3.0.0](https://github.com/CDCgov/ixa/compare/ixa-v2.2.0...ixa-v3.0.0) - 2026-08-04

### Added

- add scheduled shutdown helper
- accept Into<f64> at numeric API boundaries ([#1016](https://github.com/CDCgov/ixa/pull/1016))
- Add on_unsubscribe hook to IxaEvent ([#1005](https://github.com/CDCgov/ixa/pull/1005))

### Fixed

- harden runner config/CLI arg merging
- Moved private module docs for triggers to the public trigger types ([#996](https://github.com/CDCgov/ixa/pull/996))
- handle filtered criterion summaries ([#1011](https://github.com/CDCgov/ixa/pull/1011))
- Eagerly compute property value count indexes ([#1007](https://github.com/CDCgov/ixa/pull/1007))

### Other

- update rand requirement from ^0.9.2 to ^0.10.2 ([#1015](https://github.com/CDCgov/ixa/pull/1015))
- bump rust-toolchain from 1.96.1 to 1.97.1 ([#1030](https://github.com/CDCgov/ixa/pull/1030))
- Merge runner config args with CLI overrides
- Refactor `add_entity` and index maintenance ([#1009](https://github.com/CDCgov/ixa/pull/1009))
- update syn requirement from ^2.0.95 to ^3.0.3
- correct periodic report row counts for passive shutdown
- bump release-plz/action from 0.5.130 to 0.5.131 ([#1012](https://github.com/CDCgov/ixa/pull/1012))

## [2.2.0](https://github.com/CDCgov/ixa/compare/ixa-v2.1.0...ixa-v2.2.0) - 2026-07-13

### Added

- Deprecate the plan module ([#998](https://github.com/CDCgov/ixa/pull/998))
- Passive plans ([#981](https://github.com/CDCgov/ixa/pull/981))
- Shutdown semantics and shutdown-time plans ([#976](https://github.com/CDCgov/ixa/pull/976))

### Other

- Add RNG Debug State ([#978](https://github.com/CDCgov/ixa/pull/978))
- bump rust-toolchain from 1.96.0 to 1.96.1 ([#994](https://github.com/CDCgov/ixa/pull/994))
- Add unsubscribe support for event listeners ([#975](https://github.com/CDCgov/ixa/pull/975))

### Deprecated

- `ixa::plan::PlanId`; use `ixa::PlanId` instead ([#977](https://github.com/CDCgov/ixa/issues/977))

## [2.1.0](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0...ixa-v2.1.0) - 2026-06-29

### Added

- Triggers ([#962](https://github.com/CDCgov/ixa/pull/962))

### Other

- Audit obsolete Clippy allow attributes ([#973](https://github.com/CDCgov/ixa/pull/973))
- remove getrandom ([#970](https://github.com/CDCgov/ixa/pull/970))
- refactor integration test crates by feature scope ([#963](https://github.com/CDCgov/ixa/pull/963))
- bump actions/checkout from 6 to 7 ([#968](https://github.com/CDCgov/ixa/pull/968))
- re-export IxaEvent derive from ixa ([#967](https://github.com/CDCgov/ixa/pull/967))
- update actions versions ([#961](https://github.com/CDCgov/ixa/pull/961))
- add must use ([#959](https://github.com/CDCgov/ixa/pull/959))

## [2.0.0](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2.5...ixa-v2.0.0) - 2026-06-16

Ixa 2.0 replaces the single, hard-coded `people` module with a generalized,
type-safe **entity system**: models can now define any number of entity types
(not just `Person`) and attach strongly-typed properties to them. This is a
breaking change for every 1.x model. This release consolidates everything
released across the 2.0.0 beta line (beta1 to beta2.5).

### Breaking

- Removed the entire `people` module; `Person` must now be a user-defined entity type
- Multi-property definitions require entity-first declaration; type aliases are
  rejected in `define_multi_property!` ([#948](https://github.com/CDCgov/ixa/pull/948), [#852](https://github.com/CDCgov/ixa/pull/852))
- `IxaError` is now compatible with `anyhow` and no longer supports string-based variants
- Removed the progress-bar feature ([#879](https://github.com/CDCgov/ixa/pull/879))

### Added

- Replace universal `Property: Eq + Hash` constraint with `IndexableProperty` ([#937](https://github.com/CDCgov/ixa/pull/937))

### Fixed

- Use schedule_relative! ([#934](https://github.com/CDCgov/ixa/pull/934))
- bench_filter_indexed_entity not empty ([#943](https://github.com/CDCgov/ixa/pull/943))
- publish mdBook output to Pages artifact ([#950](https://github.com/CDCgov/ixa/pull/950))

### Other

- require entity-first multi-property definitions ([#948](https://github.com/CDCgov/ixa/pull/948))
- bump release-plz/action from 0.5.129 to 0.5.130 ([#955](https://github.com/CDCgov/ixa/pull/955))
- deploy docs from release tags ([#946](https://github.com/CDCgov/ixa/pull/946))
- Update README.md with ixa book ([#953](https://github.com/CDCgov/ixa/pull/953))
- Derive Copy and Clone for IxaEvent types ([#938](https://github.com/CDCgov/ixa/pull/938))
- Ks 935 fix println ([#947](https://github.com/CDCgov/ixa/pull/947))
- expand coverage for entity property and query helpers ([#940](https://github.com/CDCgov/ixa/pull/940))
- add gated MSRV verification ([#932](https://github.com/CDCgov/ixa/pull/932))
- Factored out `impl_property_eq_hash!` as user-facing macro ([#927](https://github.com/CDCgov/ixa/pull/927))

## [2.0.0-beta2.5](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2.4...ixa-v2.0.0-beta2.5) - 2026-06-01

### Added

- `track_periodic_value_change_counts!` macro ([#917](https://github.com/CDCgov/ixa/pull/917))
- Compare `sample_entity_whole_population` relative to "sentinel" CPU-bound benchmark ([#883](https://github.com/CDCgov/ixa/pull/883))

### Fixed

- execution stats availability messaging ([#890](https://github.com/CDCgov/ixa/pull/890))

### Other

- network-hhmodel example: Separate contact from disease progression ([#847](https://github.com/CDCgov/ixa/pull/847))
- update mdbook (0.5.3) versions ([#922](https://github.com/CDCgov/ixa/pull/922))
- *(deps)* bump qs in /integration-tests/ixa-wasm-tests ([#918](https://github.com/CDCgov/ixa/pull/918))

## [2.0.0-beta2.4](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2.3...ixa-v2.0.0-beta2.4) - 2026-05-19

### Added

- add `sample_single_excluding`and `EntitySet::sample_entity_excluding` ([#877](https://github.com/CDCgov/ixa/pull/877))
- Add benchmark chart toggles for y-axis starting at 0.0, outlier clipping ([#875](https://github.com/CDCgov/ixa/pull/875))

### Fixed

- make IxaError compatible with anyhow ([#912](https://github.com/CDCgov/ixa/pull/912))

### Other

- update action versions (cache, mise) ([#913](https://github.com/CDCgov/ixa/pull/913))
- add timeout for playwright browser install ([#902](https://github.com/CDCgov/ixa/pull/902))
- reference sir with EntityMap ([#895](https://github.com/CDCgov/ixa/pull/895))
- Make rand usage deterministic and disable default features ([#905](https://github.com/CDCgov/ixa/pull/905))
- impl Deserialize for properties ([#899](https://github.com/CDCgov/ixa/pull/899))
- Consistent Ixa capitalization ([#896](https://github.com/CDCgov/ixa/pull/896))
- handle new Criterion benchmarks in CI ([#894](https://github.com/CDCgov/ixa/pull/894))
- Properties chapter of the Ixa Book ([#866](https://github.com/CDCgov/ixa/pull/866))
- bump release-plz/action from 0.5.128 to 0.5.129 ([#885](https://github.com/CDCgov/ixa/pull/885))
- remove double vaidate on add global prop ([#891](https://github.com/CDCgov/ixa/pull/891))
- Update several dependencies ([#880](https://github.com/CDCgov/ixa/pull/880))
- Remove progress bar feature ([#879](https://github.com/CDCgov/ixa/pull/879))
- fetch benchmark history with raw GitHub media type ([#882](https://github.com/CDCgov/ixa/pull/882))
- Refactor `global_properties` to use the registry pattern ([#873](https://github.com/CDCgov/ixa/pull/873))

## [2.0.0-beta2.3](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2.2...ixa-v2.0.0-beta2.3) - 2026-05-04

### Added

- Introduce `EntityMap`, `EntityVec` ([#863](https://github.com/CDCgov/ixa/pull/863))
- `SourceSet::PopulationRange` subsumes `Empty`, `Entity`, and `WholePopulation` variants ([#854](https://github.com/CDCgov/ixa/pull/854))
- implement `Eq` and `Hash` for `Property` ([#848](https://github.com/CDCgov/ixa/pull/848))

### Fixed

- reject type aliases in define_multi_property! ([#852](https://github.com/CDCgov/ixa/pull/852))

### Other

- Replace `ValueVec` with `Vec` in `PropertyValueStoreCore` implementation ([#861](https://github.com/CDCgov/ixa/pull/861))
- migrate all queries and `add_entity` calls to use `with!` syntax. ([#856](https://github.com/CDCgov/ixa/pull/856))
- *(deps)* bump follow-redirects in /integration-tests/ixa-wasm-tests ([#845](https://github.com/CDCgov/ixa/pull/845))
- bump actions/upload-pages-artifact from 4 to 5 ([#850](https://github.com/CDCgov/ixa/pull/850))

## [2.0.0-beta2.2](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2.1...ixa-v2.0.0-beta2.2) - 2026-04-20

### Added

- Optimize `set_property` if dependent does not need partial change-event processing ([#844](https://github.com/CDCgov/ixa/pull/844))

### Other

- turn off profiling by default ([#842](https://github.com/CDCgov/ixa/pull/842))
- add clone support for entityset ([#837](https://github.com/CDCgov/ixa/pull/837))

## [2.0.0-beta2.1](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta2...ixa-v2.0.0-beta2.1) - 2026-04-06

### Added

- `smallvec` and `smallbox` optimization in `set_property` ([#835](https://github.com/CDCgov/ixa/pull/835))

### Other

- remove debugger ([#828](https://github.com/CDCgov/ixa/pull/828))
- bump actions/deploy-pages from 4 to 5 ([#830](https://github.com/CDCgov/ixa/pull/830))
- bump actions/configure-pages from 5 to 6 ([#831](https://github.com/CDCgov/ixa/pull/831))

## [2.0.0-beta2](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta1.1...ixa-v2.0.0-beta2) - 2026-03-23

### Added

- gate execution stats and plan queue tracking behind profiling feature ([#817](https://github.com/CDCgov/ixa/pull/817))
- Add execution statistics for max plans in flight and plan queue memory usage ([#815](https://github.com/CDCgov/ixa/pull/815))
- Incidence tracking
- Removed RefCell from indexes ([#799](https://github.com/CDCgov/ixa/pull/799))
- `EntitySet` and `EntitySetIterator` ([#786](https://github.com/CDCgov/ixa/pull/786))

### Fixed

- use web worker compatible timing strategy for wasm ([#820](https://github.com/CDCgov/ixa/pull/820))
- global property validation now returns type erased boxed error ([#811](https://github.com/CDCgov/ixa/pull/811))

### Other

- Added handling errors ([#809](https://github.com/CDCgov/ixa/pull/809))
- bump release-plz/action from 0.5.127 to 0.5.128 ([#807](https://github.com/CDCgov/ixa/pull/807))
- Negative time ([#803](https://github.com/CDCgov/ixa/pull/803))
- bump release-plz/action from 0.5.126 to 0.5.127 ([#774](https://github.com/CDCgov/ixa/pull/774))
- bump actions/download-artifact from 6 to 8 ([#800](https://github.com/CDCgov/ixa/pull/800))
- bump actions/upload-artifact from 6 to 7 ([#801](https://github.com/CDCgov/ixa/pull/801))

## [2.0.0-beta1.1](https://github.com/CDCgov/ixa/compare/ixa-v2.0.0-beta1...ixa-v2.0.0-beta1.1) - 2026-02-23

### Added

- ValueCountIndex. Fixes #678. ([#751](https://github.com/CDCgov/ixa/pull/751))

### Fixed

- Implement `PropertyList` and `Query` for tuples of size up to 20 ([#789](https://github.com/CDCgov/ixa/pull/789))
- check_criterion_regressions reports different stats from criterion ([#785](https://github.com/CDCgov/ixa/pull/785))
- Fixed mise `docs` task to use regular `target` directory ([#780](https://github.com/CDCgov/ixa/pull/780))
- Updated the example in the Ixa Book to use `event.current` ([#758](https://github.com/CDCgov/ixa/pull/758))

### Other

- *(deps)* bump qs in /integration-tests/ixa-wasm-tests ([#777](https://github.com/CDCgov/ixa/pull/777))
- Tweaks to Your First Model ([#787](https://github.com/CDCgov/ixa/pull/787))
- Refactor IxaError to use thiserror ([#768](https://github.com/CDCgov/ixa/pull/768))
- Improve examples ([#775](https://github.com/CDCgov/ixa/pull/775))
- parallelize check-test workflow ([#781](https://github.com/CDCgov/ixa/pull/781))
- improve benchmarks workflow ([#778](https://github.com/CDCgov/ixa/pull/778))
- improve cache ([#776](https://github.com/CDCgov/ixa/pull/776))
- Small improvements to book ([#719](https://github.com/CDCgov/ixa/pull/719))
- add benchmarks history tracking ([#765](https://github.com/CDCgov/ixa/pull/765))
- Corrected then instead of them ([#772](https://github.com/CDCgov/ixa/pull/772))
- Sampling algorithms now use nth method. Fixes #667. ([#760](https://github.com/CDCgov/ixa/pull/760))
- Faster precommit ([#764](https://github.com/CDCgov/ixa/pull/764))
- added links and getstarted to homepage ([#767](https://github.com/CDCgov/ixa/pull/767))
- add mise precommit hook for Conventional Commits ([#752](https://github.com/CDCgov/ixa/pull/752))
- Make default mise targets rust only

## [2.0.0-beta1](https://github.com/CDCgov/ixa/compare/ixa-v1.0.0...ixa-v2.0.0-beta1) - 2026-02-09

- Added entities implementation and removed people module.

## [1.0.0](https://github.com/CDCgov/ixa/compare/ixa-v0.5.0...ixa-v1.0.0) - 2026-01-12

- Final release of v1 (with people API) before entities is released (with v2).

## [0.5.0](https://github.com/CDCgov/ixa/compare/ixa-v0.4.4...ixa-v0.5.0) - 2025-12-29

### Added

- enable negative time ([#633](https://github.com/CDCgov/ixa/pull/633))

### Other

- profiling should not print if --no-stats flag is set. ([#654](https://github.com/CDCgov/ixa/pull/654))

## [0.4.4](https://github.com/CDCgov/ixa/compare/ixa-v0.4.3...ixa-v0.4.4) - 2025-12-17

### Fixed

- wasm tests ([#621](https://github.com/CDCgov/ixa/pull/621))
- wasm build in test action ([#642](https://github.com/CDCgov/ixa/pull/642))
- Fixed copy+paste error in the implementation of `sample_people`. Fixes #638. ([#640](https://github.com/CDCgov/ixa/pull/640))
- Fixed mangled callout formatting. Fixes #641. ([#644](https://github.com/CDCgov/ixa/pull/644))

### Other

- hyperfine benchmarks, groups output should not override in md file ([#648](https://github.com/CDCgov/ixa/pull/648))
- Pinned MDBook to version 0.4.52 for compatibility with the callouts plugin we use. ([#645](https://github.com/CDCgov/ixa/pull/645))

## [0.4.3](https://github.com/CDCgov/ixa/compare/ixa-v0.4.2...ixa-v0.4.3) - 2025-12-09

### Fixed

- Reset `context.shutdown_requested` when it is acted upon. Fixes #626. ([#628](https://github.com/CDCgov/ixa/pull/628))
- use generic types for ConfigReportOptions setters ([#603](https://github.com/CDCgov/ixa/pull/603))
- doc links ([#616](https://github.com/CDCgov/ixa/pull/616))

### Other

- bump release-plz/action from 0.5.119 to 0.5.120 ([#630](https://github.com/CDCgov/ixa/pull/630))
- remove polonius ([#625](https://github.com/CDCgov/ixa/pull/625))
- add profiling feature ([#622](https://github.com/CDCgov/ixa/pull/622))
- bump release-plz/action from 0.5.118 to 0.5.119 ([#619](https://github.com/CDCgov/ixa/pull/619))
- Add periodic counts benchmark ([#615](https://github.com/CDCgov/ixa/pull/615))
- bump actions/checkout from 5 to 6 ([#614](https://github.com/CDCgov/ixa/pull/614))

## [0.4.2](https://github.com/CDCgov/ixa/compare/ixa-v0.4.1...ixa-v0.4.2) - 2025-11-17

### Added

- added mise task for test:features ([#573](https://github.com/CDCgov/ixa/pull/573))

### Fixed

- now using assert_cmd::cargo::cargo_bin_cmd! insted of deprecated assert_cmd::Command::cargo_bin ([#597](https://github.com/CDCgov/ixa/pull/597))

### Other

- Add log and PersonId PersonChangeEvent/PersonCreateEvent to ixa prelude ([#604](https://github.com/CDCgov/ixa/pull/604))
- Added `cli-usage.md` to the ixa book. Fixes #577.
- move macros to macros files ([#589](https://github.com/CDCgov/ixa/pull/589))
- fix benchamarks output to PR ([#590](https://github.com/CDCgov/ixa/pull/590))
- bump release-plz/action from 0.5.117 to 0.5.118 ([#575](https://github.com/CDCgov/ixa/pull/575))
- *(deps)* bump playwright and @playwright/test in /integration-tests/ixa-wasm-tests ([#583](https://github.com/CDCgov/ixa/pull/583))
- added rust fmt rules for imports ([#586](https://github.com/CDCgov/ixa/pull/586))
- Add integration tests for ixa macros ([#579](https://github.com/CDCgov/ixa/pull/579))
- benchmarks action is broken ([#585](https://github.com/CDCgov/ixa/pull/585))

## [0.4.1](https://github.com/CDCgov/ixa/compare/ixa-v0.4.0...ixa-v0.4.1) - 2025-10-08

### Added

- Use mise for tasks and tool installation ([#562](https://github.com/CDCgov/ixa/pull/562))
- adding benchmarks for counts, change benchmark summary ([#560](https://github.com/CDCgov/ixa/pull/560))
- rand 0.9 ([#566](https://github.com/CDCgov/ixa/pull/566))
- `with_query_results` API. Fixes #540. ([#556](https://github.com/CDCgov/ixa/pull/556))
- benchmark summary ([#561](https://github.com/CDCgov/ixa/pull/561))

### Fixed

- mise should not run wildcard tasks ([#572](https://github.com/CDCgov/ixa/pull/572))

## [0.4.0](https://github.com/CDCgov/ixa/compare/ixa-v0.3.3...ixa-v0.4.0) - 2025-09-22

### Added

- Add reference model SIR benchmarks ([#544](https://github.com/CDCgov/ixa/pull/544))
- Multi-Properties and Multi-Indexing Refactor ([#518](https://github.com/CDCgov/ixa/pull/518))
- Extend PluginContext to include base plugins ([#543](https://github.com/CDCgov/ixa/pull/543))
- update-dockerfile-for-ixa ([#539](https://github.com/CDCgov/ixa/pull/539))
- Reimplemented Index to be type aware: `Index<T>`. ([#513](https://github.com/CDCgov/ixa/pull/513))
- Added a `-v` / `--verbose` commandline argument. ([#522](https://github.com/CDCgov/ixa/pull/522))

### Fixed

- Add generated cli-usage file to git ([#547](https://github.com/CDCgov/ixa/pull/547))
- Visibility of multi-property support functions used in a public macro was private. ([#538](https://github.com/CDCgov/ixa/pull/538))
- network example output dir ([#532](https://github.com/CDCgov/ixa/pull/532))

### Other

- bump actions/upload-pages-artifact from 3 to 4 ([#526](https://github.com/CDCgov/ixa/pull/526))
- bump actions/setup-python from 5 to 6 ([#527](https://github.com/CDCgov/ixa/pull/527))
- bump release-plz/action from 0.5.112 to 0.5.117 ([#535](https://github.com/CDCgov/ixa/pull/535))
- Include CLI usage in the rendered docs. Fixes #485.

## [0.3.3](https://github.com/CDCgov/ixa/compare/ixa-v0.3.2...ixa-v0.3.3) - 2025-09-08

### Added

- run tests in docker container ([#519](https://github.com/CDCgov/ixa/pull/519))

### Fixed

- remove extra codespace config ([#520](https://github.com/CDCgov/ixa/pull/520))
- updated dev codespace install ([#515](https://github.com/CDCgov/ixa/pull/515))
- Derived properties with Global Property dependencies, also removed rust lint that does not exist ([#510](https://github.com/CDCgov/ixa/pull/510))
- updating Codespaces ([#511](https://github.com/CDCgov/ixa/pull/511))
- allow uninlined_format_args lint and updated codespaces ([#509](https://github.com/CDCgov/ixa/pull/509))
- update workspaces jsons to install just and npm ([#508](https://github.com/CDCgov/ixa/pull/508))

### Other

- Examples now write their output to an output directory. Fixes #490. ([#521](https://github.com/CDCgov/ixa/pull/521))
- bump amannn/action-semantic-pull-request from 5 to 6 ([#501](https://github.com/CDCgov/ixa/pull/501))
- bump actions/checkout from 4 to 5 ([#500](https://github.com/CDCgov/ixa/pull/500))
- bump release-plz/action from 0.5.110 to 0.5.112 ([#502](https://github.com/CDCgov/ixa/pull/502))
- Bumped versions: ctor, rustyline, criterion, sysinfo. ([#506](https://github.com/CDCgov/ixa/pull/506))
- Disable pedantic and add ignore mismatched_lifetime_syntaxes ([#507](https://github.com/CDCgov/ixa/pull/507))

## [0.3.2](https://github.com/CDCgov/ixa/compare/ixa-v0.3.1...ixa-v0.3.2) - 2025-08-14

### Fixed

- Made the fields of ExecutionStatistics public ([#496](https://github.com/CDCgov/ixa/pull/496))

## [0.3.1](https://github.com/CDCgov/ixa/compare/ixa-v0.3.0...ixa-v0.3.1) - 2025-08-11

### Added

- Changed `Context::data_plugins` into a `Vec`, implemented `DataPlugin::index` method. ([#477](https://github.com/CDCgov/ixa/pull/477))
- A `justfile` with a suite of tasks for local development. Implements #459. ([#460](https://github.com/CDCgov/ixa/pull/460))

### Other

- Publicly exposed `Context::get_execution_statistics`. ([#489](https://github.com/CDCgov/ixa/pull/489))
- Added a chapter on indexing properties to the ixa book. ([#449](https://github.com/CDCgov/ixa/pull/449))
- bump release-plz/action from 0.5.108 to 0.5.110 ([#479](https://github.com/CDCgov/ixa/pull/479))
# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0](https://github.com/CDCgov/ixa/compare/ixa-v0.2.1...ixa-v0.3.0) - 2025-07-28

This release makes a breaking change to data plugins. When migrating:

* Look for instances of of `get_data_container` and replace them with `get_data`
* Look for instances of `get_data_container_mut`; if they were purely for initialization of
  the data container, they can be removed or replaced with `get_data`.
  If a mutable reference is actually needed, replace with `get_data_mut`
* Look for instances of `define_data_plugin`; you may be able
  to move code that was previously outside of the macro into the initializer

### Added

- [**breaking**] New data plugin API ([#464](https://github.com/CDCgov/ixa/pull/464))

### Fixed

- Silenced a handful of warnings that are only emitted for the `web_api` feature. ([#469](https://github.com/CDCgov/ixa/pull/469))

### Other

- Made the check for a request of zero sampled people more robust, which potentially avoids a panic deeper in the code path. ([#474](https://github.com/CDCgov/ixa/pull/474))
- enable markdownlint and ignore CHANGELOG.md ([#462](https://github.com/CDCgov/ixa/pull/462))

## [0.2.1](https://github.com/CDCgov/ixa/compare/ixa-v0.2.0...ixa-v0.2.1) - 2025-07-14

### Added

- Added `execution_stats.rs` that implements collecting profiling data. ([#427](https://github.com/CDCgov/ixa/pull/427))

### Fixed

- define_multi_property_index should not references private module ([#450](https://github.com/CDCgov/ixa/pull/450))

### Other

- release-pr should run every 2 weeks ([#446](https://github.com/CDCgov/ixa/pull/446))
- Added a command line flag for a timeline progress bar. ([#426](https://github.com/CDCgov/ixa/pull/426))
- Unorphands numeric.rs, which was accidentally orphaned in #333. ([#443](https://github.com/CDCgov/ixa/pull/443))
- fix define_report macro ( renamed from create_report_trait) ([#447](https://github.com/CDCgov/ixa/pull/447))
- fix performance md ([#445](https://github.com/CDCgov/ixa/pull/445))

## [0.2.0](https://github.com/CDCgov/ixa/compare/ixa-v0.1.2...ixa-v0.2.0) - 2025-07-07

### Added

- Adds `filter_people`, which removes people from a vector. Fixes #435. ([#437](https://github.com/CDCgov/ixa/pull/437))
- Added wasm integration tests with playwright ([#410](https://github.com/CDCgov/ixa/pull/410))
- Added a progress bar feature and modified the logging module to accommodate it. ([#416](https://github.com/CDCgov/ixa/pull/416))
- add sample people ([#422](https://github.com/CDCgov/ixa/pull/422))
- Resources for learning Rust for ixa development ([#412](https://github.com/CDCgov/ixa/pull/412))
- Wasm Compatibility, including a new Wasm logger ([#379](https://github.com/CDCgov/ixa/pull/379))
- Add PluginContext trait for Context ([#385](https://github.com/CDCgov/ixa/pull/385))
- Use a fast pseudorandom number generator ([#380](https://github.com/CDCgov/ixa/pull/380))

### Fixed

- person_property debug trait ([#413](https://github.com/CDCgov/ixa/pull/413))
- Fix paths for mdbook, turn off create-missing ([#395](https://github.com/CDCgov/ixa/pull/395))

### Other

- use PluginContext ([#438](https://github.com/CDCgov/ixa/pull/438))
- Silences a few lints new in the latest Rust release. ([#442](https://github.com/CDCgov/ixa/pull/442))
- edits to book re SIR terminology ([#432](https://github.com/CDCgov/ixa/pull/432))
- Added a section on performance and profiling in the Ixa Book. Fixes #407. ([#425](https://github.com/CDCgov/ixa/pull/425))
- Update context.rs ([#431](https://github.com/CDCgov/ixa/pull/431))
- Made in-source references to input files for examples more robust. Fixes #374. ([#428](https://github.com/CDCgov/ixa/pull/428))
- bump release-plz/action from 0.5.107 to 0.5.108 ([#418](https://github.com/CDCgov/ixa/pull/418))
- add action to Check Conventional Commits ([#415](https://github.com/CDCgov/ixa/pull/415))
- Disable markdown lint ([#420](https://github.com/CDCgov/ixa/pull/420))
- Add release plz config to use conventional commits ([#411](https://github.com/CDCgov/ixa/pull/411))
- Update dependabot.yaml ([#382](https://github.com/CDCgov/ixa/pull/382))
- Remove duplicate `For instance` from docs ([#383](https://github.com/CDCgov/ixa/pull/383))

## [0.1.2](https://github.com/CDCgov/ixa/compare/ixa-v0.1.1...ixa-v0.1.2) - 2025-06-06

### Added

- Added the `ixa-fips` crate as a member of the workspace.
- Add prelude ([#333](https://github.com/CDCgov/ixa/pull/333))
- Add disallowed methods to linter - hashmap, hashset ([#335](https://github.com/CDCgov/ixa/pull/335))
- Support multi-property indexes ([#309](https://github.com/CDCgov/ixa/pull/309))
- Improve display of Option in reports ([#370](https://github.com/CDCgov/ixa/pull/370))

### Fixed

- subscribe_to_event for derived properties should work even before adding people ([#347](https://github.com/CDCgov/ixa/pull/347))

### Other

- Make debugger and web API options with feature flags
- Narrative-style documentation for the Random module ([#361](https://github.com/CDCgov/ixa/pull/361))
- Add dependabot.yaml. Closes #355. ([#356](https://github.com/CDCgov/ixa/pull/356))
- Added a more helpful error message when a duplicate global property causes a panic. ([#373](https://github.com/CDCgov/ixa/pull/373))
- Added the `'static` constraint to `PersonProperty` and changed `PersonProperty + 'static` to `PersonProperty` everywhere. ([#372](https://github.com/CDCgov/ixa/pull/372))
- Dependencies are now listed in `[workspace.dependencies]` and inherited in packages that depend on them via `my_dependency.workspace = true`.
- Workspace members and examples with their own `Cargo.toml` inherit the values of the fields repository, license, edition, homepage, and authors from the workspace.
- Use `FromRepr` instead of `transmute` for `u8` to `USState` conversion.
- Added cache to the github build ([#348](https://github.com/CDCgov/ixa/pull/348))
- Use glob pattern for workspace members ([#345](https://github.com/CDCgov/ixa/pull/345))
- Modified workspace members to opt in to workspace lint exceptions.
- Vendor `almost_eq`, `convergence`, and the `assert_almost_eq!` macro from statrs@0.18.0 (prec.rs), which are implemented on top of the small `approx` crate.
- New benchmark action ([#326](https://github.com/CDCgov/ixa/pull/326))
- Add bench=false to benchmarks package ([#327](https://github.com/CDCgov/ixa/pull/327))
- Move integration tests to unpublished sub crate ([#320](https://github.com/CDCgov/ixa/pull/320))

## [0.1.1](https://github.com/CDCgov/ixa/compare/ixa-v0.1.0...ixa-v0.1.1) - 2025-04-30

### Added

- Breakpoint, "next", and "halt" implementation. Fixes [#163](https://github.com/CDCgov/ixa/pull/163). ([#249](https://github.com/CDCgov/ixa/pull/249))
- Markdown lint to pre-commit ([#298](https://github.com/CDCgov/ixa/pull/298))

### Fixed

- Fix double borrow during property registration ([#312](https://github.com/CDCgov/ixa/pull/312))

### Other

- Restored workspace, correct versions to Cargo.toml ([#321](https://github.com/CDCgov/ixa/pull/321))
- Fixed broken `include` in the Ixa book. Fixes [#302](https://github.com/CDCgov/ixa/pull/302). ([#306](https://github.com/CDCgov/ixa/pull/306))
- Updated setup script to use released ixa in cargo ([#300](https://github.com/CDCgov/ixa/pull/300))
- Fixed extra semicolon ([#313](https://github.com/CDCgov/ixa/pull/313))
- Fixed book summary chapters ([#319](https://github.com/CDCgov/ixa/pull/319))
- Integrated Benchmarks Into CI ([#215](https://github.com/CDCgov/ixa/pull/215))
- Added contributor docs ([#295](https://github.com/CDCgov/ixa/pull/295))

## [0.1.0](https://github.com/CDCgov/ixa/compare/ixa-v0.0.1...ixa-v0.1.0) - 2025-03-21

### Changed

- This is the first pre-production release of ixa 0.1.0, see documentation at [https://ixa.rs/book](https://ixa.rs/book)
