# The Disease Module

The disease module is in charge of everything that happens between people: who
infects whom, when, and how long a person stays infectious. We will not write
that machinery ourselves. Ixa ships a module called `core_epi` with the building
blocks most transmission models share, and our job is to describe our disease to
it.

Create the file `src/disease.rs` and add `mod disease;` to the top of
`src/main.rs` right next to the `mod people;` statement.

## Parameters

Recall our abstract model: an infectious person makes infection attempts at a
constant rate for as long as they are infectious, and the infectious period is
exponentially distributed. Our parameters file already has a parameter for each
of those, plus the number of people who are infected at the start:

- `infectiousness` is the number of infection attempts an infectious person
  makes per day.
- `infectious_period` is the mean number of days a person is infectious.
- `initial_infections` is the number of people infected at the start.

## Imports

`core_epi` has its own prelude, which we import beside Ixa's. You can have your
IDE add the other imports for you as you go, or you can add them yourself now.

```rust
// disease.rs
{{#rustdoc_include ../../models/disease_model/src/disease.rs:imports}}
// ...the rest of the file...
```

## Naming the disease

A model describes a disease to `core_epi` by implementing two traits on
`Context`: `InfectionManager`, for what happens within an infected person, and
`TransmissionManager`, for how infection passes between people. Both take a
_marker type_ that names the disease:

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:marker}}
```

`Disease` holds no data. It exists so that a model with two diseases can
implement the traits once for each.

## The Infection Manager

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:infection_manager}}
```

The first two lines of the implementation answer two questions `core_epi` has
about our model:

- `type Entity = Person` says who gets infected. `core_epi` does not define a
  person; it uses the entity from our people module.
- `type Details = ()` says that an infection carries no extra data. A model with
  several variants of a disease would record the variant here.

### How infectious is a person?

`core_epi` calls `draw_infectiousness_rate_fn()` each time someone is infected.
We return a _rate function_: how infectious this person is at each moment of
their infection.

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:draw_infectiousness_rate_fn}}
```

We read the two parameters we need, then sample the length of this person's
infectious period from the exponential distribution with mean
`infectious_period`. Then `ConstantRateFn::new(rate, duration)` describes
someone who makes `infectiousness` attempts per day for that long and none
afterwards. The `.into()` converts it to the `RateAssignment` the method
returns.

To sample a random number we need a random number source, which we define with
`define_rng!`:

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:define_rng}}
```

> [!INFO] Random Number Generators
>
> Each module generally defines its own random number source with `define_rng!`,
> avoiding interfering with the random number sources used elsewhere in the
> simulation in order to preserve determinism. In Monte Carlo simulations,
> _deterministic_ pseudorandom number sequences are desirable because they
> ensure reproducibility, improve efficiency, provide control over randomness,
> enable consistent statistical testing, and reduce the likelihood of bias or
> error. These qualities are critical in scientific computing, optimization
> problems, and simulations that require precise and _verifiable_ results.

### What happens to an infected person?

`core_epi` keeps track of who is infected and how infectious they are, but it
knows nothing about our `InfectionStatus` property and it has no notion of
recovery. Those belong to our model, and `on_infected()` is where we take care
of them. `core_epi` calls it for every new infection.

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:on_infected}}
```

The method does two things:

1. It changes the person's `InfectionStatus` to infected (`InfectionStatus::I`)
   with `set_property()`.
2. It schedules the person's recovery. `infectiousness_end_time()` gives the
   time at which the rate function we drew for this person ends, and
   `add_plan()` inserts a plan into the timeline for that time. When the
   simulation reaches it, the plan sets the status to `InfectionStatus::R`.

Notice that the plan is just a Rust function, written here as a closure. This is
convenient when the function is only a line or two.

> [!INFO] Closures and Captured Variables
>
> The `move` keyword in the syntax for Rust closures instructs the closure to
> take ownership of any variables it uses from its surrounding context, which
> are known as captured variables. Normally, when a closure refers to variables
> defined outside of its own body, it borrows them, which means it uses
> references to those values. However, with `move`, the closure takes full
> ownership by moving the variables into its own scope. This is especially
> useful when the closure must outlive the current scope or be passed to another
> thread, as it ensures that the closure has its own independent copy of the
> data without relying on references that might become invalid.

## The Transmission Manager

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:transmission_manager}}
```

That is the whole implementation. Every method of `TransmissionManager` has a
default, and together the defaults are exactly our abstract model:

- Each attempt is aimed at one other person, chosen uniformly at random from the
  whole population.
- The attempt infects that person only if they have never been infected, so a
  recovered person is immune.

Behind this one line, `core_epi` schedules each infectious person's attempts as
plans on the timeline, in the same way we scheduled recovery. A model in which
people meet in households or schools, or in which immunity wanes, overrides the
methods that differ. See the [`core_epi` topic](../topics/core-epi.md) when you
get there.

## The module's `init()` function

```rust
{{#rustdoc_include ../../models/disease_model/src/disease.rs:init}}
```

`setup_transmission_loop()` tells `core_epi` to start scheduling infection
attempts for anyone who is infected, and `seed_infections()` infects
`initial_infections` people sampled at random from the population. The first
argument of `seed_infections()` is a query. We pass `Person` and no property
filters, which means we want to sample from everyone. If we wanted to, we could
pass filters with the `with!` macro (e.g.,
`with!(Person, Region("California"))`).

Add `disease::init(context);` to `main.rs` after `people::init(context);`: the
people have to exist before we can infect any of them.

Notice how little this module knows about the rest of the model. It reads the
parameters and imports the `Person` entity and the `InfectionStatus` property
from the people module, and nothing else, demonstrating the software engineering principle of
[modularity](https://en.wikipedia.org/wiki/Component-based_software_engineering).
