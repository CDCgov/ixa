# The Incidence Reporter

An agent-based model does not output an answer at the end of a simulation in the
usual sense. Rather, the simulation evolves the state of the world over time. If
we want to track that evolution for later analysis, it is up to us to collect
the data we want to have. The built-in report feature makes it easy to record
data to a CSV file during the simulation.

Our model will only have a single report that records the current in-simulation
time, the `PersonId`, and the `InfectionStatus` of a person whenever their
`InfectionStatus` changes. We define a struct representing a single row of data.

```rust
// in incidence_report.rs
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:IncidenceReportItem}}
```

The fact that `IncidenceReportItem` derives `Serialize` is what makes this magic
work. We define a report for this struct using the `define_report!` macro.

```rust
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:define_report}}
```

## Events

How does the report know when a person's `InfectionStatus` changes? The
infection module changes it, but it would be poor design for the infection
module to call the report directly: every new consumer of that information would
mean another change to the infection module. Instead, modules can subscribe to
_events_. Ixa
emits an event whenever a property changes, and any module can register a
function to be called in response.

```rust
// in incidence_report.rs
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:infection_status_event}}
```

This line isn't defining a new struct or even a new type. Rather, it defines an
alias for `PropertyChangeEvent\<E: Entity, P: Property\<E>>` with the generic
types instantiated for the property we want to monitor, `InfectionStatus`. This
is effectively the name of the event we subscribe to.

The event handler is just a regular Rust function that takes a `Context` and an
`InfectionStatusEvent`, the latter of which holds the `PersonId` of the person
whose `InfectionStatus` changed, the current `InfectionStatus` value, and the
previous `InfectionStatus` value.

```rust
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:handle_infection_status_change}}
```

Just pass a `IncidenceReportItem` to `context.send_report()`! We also emit a
trace log message so we can trace the execution of our model.

## The module's `init()` function

In the `init()` function there is a little bit of setup needed. Also, we can't
forget to register this callback to listen to `InfectionStatusEvent`s with
`subscribe_to_event()`.

```rust
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:init}}
```

Note that:

- the configuration you do on `context.report_options()` applies to all reports
  attached to that context;
- using `overwrite(true)` is useful for debugging but potentially devastating
  for production;
- a handler only receives events emitted after it subscribes, so in `main.rs`
  we initialize the report before the infection module, which infects the first
  people as soon as it is initialized;
- like the one in the parameters module, this `init()` function returns a
  result, which will be whatever error that `context.add_report()` returns if
  the CSV file cannot be created for some reason, or `Ok(())` otherwise.

If your IDE isn't capable of adding imports for you, the external symbols we
need for this module are as follows.

```rust
{{#rustdoc_include ../../models/disease_model/src/incidence_report.rs:imports}}
```
