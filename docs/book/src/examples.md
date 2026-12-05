# Examples

The following examples are included in the [`examples/`](https://github.com/CDCgov/ixa/tree/main/examples) directory:

## Feature Demos

### `basic`

A minimal example that creates a `Context`, schedules a single plan, and prints
the current simulation time. Good starting point for understanding the basic
structure of an Ixa model.

```sh
cargo run --example basic
```

### `parameter-loading`

Demonstrates how to load simulation parameters from a JSON file using
`load_parameters_from_json` and store them as global properties.

```sh
cargo run --example parameter-loading
```

### `population-persistence`

Generates a small population, saves all entity counts and non-derived property
values, then loads the population into a fresh context and runs a toy model.

```sh
cargo run --example population-persistence
```

### `profiling`

Demonstrates the profiling module: counting events, opening spans, computing
statistics, and writing profiling data to JSON.

```sh
cargo run --example profiling --features profiling
```

## End-to-end Examples

### `basic-infection`

A simple SIR model with a constant force of infection applied to a
homogeneous population. Demonstrates entity definitions, property changes,
event observation, and report writing.

```sh
cargo run --example basic-infection
```

### `births-deaths`

Extends the basic infection model with birth and death processes, age groups,
and age-varying force of infection. Demonstrates dynamic population changes,
plan cancellation on death, and person property lookups.

```sh
cargo run --example births-deaths
```

### `network-hhmodel`

A network module (using Ixa's `network` extentension) which loads a population
with household structure from CSV files and spreads infection along network edges
with different transmission rates by edge type.

```sh
cargo run --example network-hhmodel
```

### `network-random`

A minimal SI model on a random contact network. It connects 100 people with an
Erdős–Rényi graph from `ixa::network` and spreads infection along its edges
from one index case, so the epidemic reaches everyone connected to it.

```sh
cargo run --example network-random
```

### `core-epi`

A minimal `core_epi` model using homogeneous mixing with all
`TransmissionManager` defaults. The model only provides an infectiousness rate
function and an `on_infected` handler.

```sh
cargo run --example core-epi
```

### `core-epi-antiviral`

Extends `core-epi` with an antiviral intervention: a fraction of infected people
start treatment after a delay, reducing their infectiousness for the rest of the
infection. Runs with the same seed with and without coverage and prints both
final epidemic sizes.

```sh
cargo run --example core-epi-antiviral
```

### `core-epi-settings`

Models transmission through settings (household, school, workplace, and
community) using `core_epi`'s settings module. Loads a line list from CSV,
builds setting groups from its IDs, and distributes each person's contacts
across settings with an itinerary.

```sh
cargo run --example core-epi-settings
```

### `core-epi-variants`

Models two variants of one pathogen using `core_epi`'s infection details. The
variant determines the infectiousness rate function, cross-immunity from prior
infection, and vaccine efficacy. An escape variant is seeded after the first
wave and causes reinfections.

```sh
cargo run --example core-epi-variants
```

### `core-epi-geography`

Extends `core-epi-settings` by placing households, schools, and workplaces in
counties of a state using `core_epi`'s regions module, and applies county,
school-location, and statewide interventions with group modifiers.

```sh
cargo run --example core-epi-geography --features core_epi
```

### `core-epi-network-geography`

Models the `core-epi-settings` line list as a multi-layer contact network
(`Household`, `School`, `Workplace`) with a county on each edge, applying mask
interventions scoped by workplace region and by resident county.

```sh
cargo run --example core-epi-network-geography --features core_epi
```

## External examples

* [ixa-epi-covid](https://github.com/CDCgov/ixa-epi-isolation)
* [ixa-epi-isolation](https://github.com/CDCgov/ixa-epi-isolation)
