# Networks

The `network` module will represent contact relationships used by agent-based
transmission models. It should support networks supplied by data and networks
generated synthetically when data are incomplete.

This document intentionally keeps concrete examples. Each example should
eventually become an API requirement, an acceptance test, or a documented
non-goal.

## Definitions

Key terms from network science, epidemiology, statistics, and software design
used throughout this document.

- **Agent/node:** an entity in a network, such as a person, location, hospital,
  or workplace.
- **Edge:** a relationship or possible contact between two nodes. An edge does
  not necessarily mean that transmission occurs.
- **Layer:** a category of relationship, such as household, school, workplace,
  or casual partnership. The same two people may have edges in several layers.
- **Active edge:** an edge that currently produces contact opportunities. A
  school edge may be inactive during school closure and active again later.
- **Weight/intensity:** a numeric value describing contact frequency, duration,
  or another quantity. The model must state which meaning applies.
- **Transmission multiplier:** a factor that changes transmission risk without
  necessarily changing whether contact occurs. For example, masking may leave
  an edge active while reducing its multiplier to `0.3`.
- **Provenance:** information about where a network, edge, or attribute came
  from and what happened to it. For example, an edge may come from a workplace
  survey, be adjusted by a generator, and then be rewired during a simulation.
- **Calibration:** adjusting generator parameters so that a generated network
  matches target data, such as an observed degree distribution.
- **Observation model:** a model of what data collection can see, which may
  differ from the true network because of missing edges, recall errors, or
  reporting delays.
- **Hydration:** creating or populating Ixa entities and network edges from
  stored input data.
- **Hazard rate:** the instantaneous rate used to model the chance that an event,
  such as a transmission opportunity, occurs.
- **Assortativity:** the tendency for connected nodes to have similar attributes,
  such as age, occupation, or risk category.

When a term could have multiple meanings, the implementation should define it
with a small example and, where useful, an explicit field name. For example,
`active`, `contact_intensity`, and `transmission_multiplier` are clearer than
using one generic `weight` field for all three concepts.

## Scope and ownership

The network module should own who can contact whom, layers, edge attributes,
network state, edge formation and dissolution, generation, loading, validation,
and statistics.

The transmission module should own infectiousness, susceptibility, pathogen
state, hazard evaluation, and infection events. A network should expose contact
opportunities to transmission rather than directly infecting agents.

The settings module should remain available for homogeneous or group-based
mixing. A model should be able to use settings and networks together, including
within the same type of setting.

For example, a small school might use homogeneous mixing through the settings
module, while a large school uses a non-homogeneous contact network. The model
should be able to change that choice when an intervention takes effect.

### Priorities

Initial implementation:

- typed nodes and named layers;
- directed or bidirectional simple edges with optional edge data;
- specify whether multiple edges or self-loops are permitted;
- no-self-loop and duplicate-edge validation when not permitted;
- add, remove, update, query, and iterate operations;
- active/inactive edge state;
- scheduled edge formation and dissolution;
- layer-aware contact queries for transmission;
- loading and storing populations and edge lists;
- deterministic snapshots and replay;
- basic network statistics and validation reports;
- intervention hooks.

Later implementation:

- synthetic population generation;
- dynamic rewiring and calibration during simulation;
- partitioning and metapopulation coupling;
- hypergraphs and bipartite person-location networks;
- lazy or implicit contact generation;
- agent entry, membership initialization, and removal lifecycle hooks;
- observation and inference models.

Research roadmap:

ERGMs, ABC-SMC, MCMC calibration, GANs, VAEs, normalizing flows, and other
advanced inference or generative methods should use stable network and
generator interfaces rather than define the core network API.

These methods are valuable but should not determine the basic network API. They
are often computationally expensive, require specialized data or statistical
expertise, and may have convergence, dependency, or reproducibility concerns. The
core module should provide the infrastructure they need while allowing them to
remain separate packages or optional integrations:

```text
stable network API
        ↓
generator interface
        ↓
simple generators now; advanced research methods later
```

All generators should eventually have a common shape, conceptually like:

```text
generate_population(inputs, constraints, random_seed)
    -> network + diagnostics + provenance
```

### Reproducibility as a flagship feature

Reproducibility should be a primary design goal of the network module, not
only a property of a particular random seed. A simulation should be possible
to inspect, repeat, compare, and audit after the original input data or
generator is no longer available in its original form.

Network generation, population construction, transmission, interventions, and
reporting should use separate, named random-number streams. A change to
transmission randomness should not silently change the generated population or
network. Where a process is intentionally coupled to another process, that
coupling should be explicit and recorded.

The module should support:

- deterministic network and population snapshots;
- replay of network state changes independently of transmission randomness when
  the generation process permits it;
- stable agent identifiers that remain comparable across scenarios;
- versioned serialization formats and schema migrations;
- hashes or fingerprints for input data, generator configuration, network
  state, and model configuration;
- a manifest recording code and dependency versions, platform details, random
  seeds or stream identifiers, input sources, transformations, and assumptions;
- event logs for edge formation, dissolution, activation, deactivation, and
  intervention-driven changes;
- deterministic iteration and serialization where ordering can affect random
  draws or downstream results;
- common-random-number support for paired counterfactuals, so scenarios can
  share the same random variation while changing only the specified network or
  intervention;
- validation that a replayed network matches the original at selected
  checkpoints, with useful diagnostics when it diverges.

For a counterfactual experiment, the manifest should make the distinction
between fixed and changed inputs explicit:

```text
fixed:
  population identifiers, attributes, household network, disease seed
changed:
  workplace assignments, workplace edges, contact intensity
shared random streams:
  population, household network, transmission
changed random streams:
  workplace rewiring
```

Reproducibility has meaningful boundaries. A replay may not be independent of
transmission randomness when behavior or network generation responds to
observed prevalence. In that case, the dependency should be represented in the
event log and manifest rather than hidden. Parallel execution should also
define whether results are invariant to worker count and scheduling; if they
are not, the source of nondeterminism should be documented.

The test suite should include golden snapshots, replay tests, round-trip
serialization tests, same-seed equivalence tests, and paired-scenario tests
that verify that only the declared counterfactual components changed. These
capabilities should be available through a concise public API rather than
requiring custom audit code for every model.

### Scientific evidence and assumptions

The same auditability should apply to scientific assumptions, not only to
randomness and network state. Ixa makes every important assumption explicit,
traceable, testable, uncertainty-aware, and difficult to confuse with
established evidence.

Parameters and mechanisms should record whether they are directly observed,
estimated from published evidence, calibrated, inferred, supplied by subject-
matter experts, extrapolated beyond the evidence population, or temporary
placeholders. The model should preserve citations, applicability, uncertainty,
and justification for those choices, and should distinguish fitted agreement
with observed data from independent validation.

### Advanced network calibration

Calibration methods tune a generator so that a generated network resembles
observed network properties. For example, target data might specify:

```text
average household size:              2.6
school degree distribution:          target histogram
workplace age assortativity:         0.42
clustering coefficient:              0.18
```

An ERGM or stochastic block model method may repeatedly propose edge changes, 
calculate how well the network matches the targets, and retain better
configurations. This can be useful but slow, and convergence must be checked. 
It should initially run as a preprocessing or calibration phase:

```text
data → calibrate generator → save parameters/network → run simulations
```

It should not need to run inside every transmission event loop, but may happen
depending on the network generating model. The module should record target
statistics, generated statistics, iteration counts, convergence status,
random seeds, and input-data versions.

### Simulation-based inference

ABC-SMC and related methods are useful when a likelihood is difficult to
calculate. For example, the model may not know the average number of casual
partnerships or partnership dissolution rate.

The inference method can simulate networks and outbreaks, compare summary
statistics with observations, and retain parameter values that produce
sufficiently similar results. The network module should provide reproducible
generation, summary statistics, validation, provenance, and comparison of
generated and observed networks. The ABC-SMC algorithm itself can remain in a
separate inference package.

### Optimization-based synthesis

Iterative proportional fitting, maximum entropy, simulated annealing, and
greedy search can adjust a synthetic population or network until it matches
known margins.

For example, census data might specify that 30% of households have one person,
35% have two people, 25% have three people, and 10% have four or more people.
Census data might also specify more detail on the composition of households
with relationships and ages. Contact data might also specify that school
contacts are concentrated among people of similar ages. A generator can
construct the household population and then adjust school assignments and
edges to satisfy both constraints.

These methods may be more practical than deep learning for an initial
data-informed generator because their constraints and failures are easier to
explain.

### Probabilistic synthetic populations

CART, predictive mean matching, Bayesian networks, and related methods can
assign attributes or memberships when individual-level data are unavailable.
Given age, location, employment status, and household information, a method
might estimate whether an adult works in healthcare, which school a child
attends, whether two people share a workplace, or what type of partnership a
person forms.

These methods must represent uncertainty. The generator needs to produce
multiple plausible populations or networks rather than one authoritative
network.

### Deep generative models

GANs, VAEs, and normalizing flows could learn complex distributions of degree,
community structure, temporal contacts, attributes, or mobility. They also add
requirements for training datasets, model versioning, evaluation metrics,
hardware and dependency management, explainability, and out-of-distribution
detection. Generated outputs should be checked to ensure that they do not
simply reproduce unusual source records. Privacy review is only required when
inputs or outputs could contain sensitive or re-identifiable information.

They should therefore be optional external generators that implement the same
generator interface.

### Research-generator contract

The core network module should provide the infrastructure that all research
methods need:

- network construction and mutation;
- entity and layer validation;
- deterministic random streams;
- snapshots and serialization;
- network statistics;
- target-statistic comparison;
- diagnostics and failure reports;
- provenance and data-source tracking;
- repeatable generation.

For example, an advanced generator should be able to report:

```text
target mean degree:       4.0
generated mean degree:    4.2
target assortativity:     0.35
generated assortativity:  0.31
iterations:               12,000
converged:                false
random seed:              12345
input data version:       contact-data-v3
```

### Recommended implementation order

Advanced generation should be implemented in stages:

1. Input data and provenance.
2. Basic generators and network statistics.
3. Matrix reweighting and iterative proportional fitting.
4. Dynamic rewiring and simple calibration.
5. ABC-SMC or other in-simulation based inference.
6. ERGM/MCMC integration, other constraint-based optimization
7. Probabilistic synthetic-population methods.
8. Deep generative models.

This gives the team useful data-informed capabilities early while ensuring that
later research methods plug into a stable, testable foundation.

## Network representation

### Network invariants

When a network is created, it should declare rules about permissible edges:

- undirected/bidirectional or directed edges;
- single or multiple/parallel edges;
- unweighted or weighted edges;
- self-loops allowed or forbidden;
- whether all layers share the same rules.

The current implementation is directed, loop-free, and allows at most one edge
per neighbor per layer. If this remains intentional, document it as the default
contract. If parallel edges are needed, introduce them as an explicit network
kind rather than an accidental property of some generators.

Mixed edge rules make generators and rewiring algorithms harder to validate.
For example, an algorithm that assumes no self-loops or duplicate edges should
not be usable with a network that permits them.

### Edge attributes

Edges may carry duration or start/end times, intensity or weight, contact type,
direction, active/inactive status, and provenance or source identifiers.

Weight should have a defined meaning. It might represent contact frequency or
time in proximity; those are not interchangeable. Transmission modifiers can
depend on edge attributes but are in the scope of the transmission module. The
transmission module must define how edge data combine with infectiousness,
susceptibility, and other modifiers.

For example, proximity and skin-to-skin contact can have different transmission
risks. In sexual networks, different sex acts can carry different transmission
potential. Direction matters here as well; transmission potential is different 
for some sex acts depending on who is the receiving or giving partner. 

An active edge is a relationship that currently produces contact opportunities.
An inactive edge still exists in the structural network but is temporarily
excluded from contact sampling or edge generation in dynamic networks. For
example, a household edge may be active continuously, while a school edge
becomes inactive during school closure. The school network can then be restored
without generating it again.

An inactive edge is different from an edge with zero weight, because the meaning
of weight must be defined. Weight means contact intensity and zero weight may
mean that no contact occurs. In general, zero weight edges should not be used; 
instead models should use edge removal or make edges inactive to represent no contact
occuring. For contact to occur but not result in transmission, transmission modifiers
should be used.

For example:

```text
school closure:  edge exists, active = false
masking:         edge exists, active = true, transmission_multiplier = 0.3
no relationship: edge is removed, or is never created
```

The distinction affects contact tracing, network statistics, intervention
restoration, and transmission. An inactive edge might be excluded from current
degree but retained for historical tracing; a zero transmission multiplier
might still allow a contact to be observed. The API should therefore avoid
using `weight = 0` as a universal substitute for inactive, unavailable, or
non-transmitting edges.

Parallel edges and weighted edges are different. A person pair may have one
contact in a household layer and another in a workplace layer. If those are
collapsed into one storage layer for efficiency, original layer membership must
remain available for interventions, attribution, and analysis.

### Layered networks

Layers should support per-layer transmission parameters, interventions,
statistics, generation, and temporal behavior.

Examples include households, schools, workplaces, community spaces, and
healthcare settings. In sexual network models, layers might represent
long-term, casual, and one-time partnerships.

The API must define whether contacts in two layers produce two independent
hazards, are combined into one hazard, or are deduplicated before 
transmission (relevant when alpha = 0).

### Temporal networks

Temporal networks should represent edge formation and dissolution as explicit
state changes or intervals. Specify whether intervals are open, closed, or
half-open; whether an active edge can be updated; whether history is retained;
how deleted edges can be recreated; how future contact events are cancelled;
and how network history is replayed independently of transmission randomness.
As an example, separate random number generators can set up for initial graph
instantiation, dynamic network generation, and transmission events. Network 
replay independent of transmission randomness is not guaranteed when contact
generation is dependent on transmission, for example behavioral changes reducing
partnership formation during periods of higher observed prevalence. 

Dynamic networks may be generated from forecast event plans. For example, an
ERGMs-like method may run an MCMC-like process to choose edges that preserve
target statistics as the network changes. Other methods may rewire several
edges by swapping endpoints. These are generator strategies, not requirements
that every network run MCMC during transmission.

### Hypergraphs and group-based contacts

Hypergraphs or group contacts are useful for gatherings, classrooms, and
households where contact patterns approximate homogeneous mixing.

The settings module likely covers many of these cases. The network design must
show how the two modules interact. For example, some small schools can use
settings-based mixing while larger schools use a network, and a school closure
can change which representation is active. It is yet to be determined what
additional capabilities hypergraphs would bring so this may not be needed.

### Bipartite person-location networks

Person-location networks should support locations as nodes with their own state,
including shared-air or fomite contamination, ventilation, occupancy, capacity,
location type, and geographic area.

Capacity matters for realistic resource strategies. For example, a hospital may
have only a fixed number of beds, quarantine rooms, or staff. Using a room for
quarantine has to be balanced with occupancy limits. Questions about moving people
between rooms or transporting them to another facility with capacity have been
raised. Our models should be able to distinguish global resource limits from local limits.

### Lazy or implicit contact generation

Some models should draw contacts on demand rather than store the complete
network. Options include a contact process, a Poisson rate per agent, an
edge-Markovian on/off process, or a temporary cache.

These are not equivalent. Naive on-demand generation can create ordering and
clustering artifacts and can be difficult to fit to observed contact data. The
chosen process must document its implied network structure and reproducibility.

Still to determined if this type of method would be needed. 

## Network generation and calibration

### Generators

Ixa native generators or integrations may include:

- Erdős-Rényi random networks;
- regular lattice networks;
- small-world networks, in one or two dimensions;
- scale-free networks;
- exponential random graph models;
- configuration models using a specified degree distribution;
- degree-corrected methods;
- spatial and gravity models;
- co-location models;
- thresholded k-nearest-neighbor models;
- clustered networks and clustering of an existing network;
- activity-driven networks;
- attribute-assortative models for homophily.

Every generator should document inputs, random streams, constraints, failure
behavior, and diagnostics. It should be possible to validate whether it
actually produced the requested properties.

### Network statistics

The `network` module should provide or integrate with

- degree distributions;
- mean and variance of degree;
- higher moments of the degree distribution;
- giant connected component;
- number of components; 
- assortativity,
- local and global (average) clustering;
- transitivity; 
- modularity; 
- and community structure.

Provide layer-specific and time-specific versions where applicable for
diagnostics on generation.

### Calibration

Calibration tools should tune generator parameters to target statistics or
observations. Possible methods include ABC-SMC, MCMC, simulated annealing,
greedy search, and proportional fitting.

Distinguish calibration before a simulation, calibration during dynamic network
generation, calibration jointly with transmission parameters, and calibration
against an observed incomplete network.

For more expensive methods such as ERGMs, calibrate once, store the resulting network
or parameters, and run many forward simulations without repeating calibration.
In some cases, like dynamic ERGMs, in-simulation evaluation of candidate edges will
be required.

### Data-informed synthetic populations

Synthetic populations may model where people live and how they contact one
another through households and living quarters, congregate settings,
workplaces, schools, community spaces, healthcare settings, timed itineraries,
setting-specific contact weights, day-of-week changes, mobility flows,
co-location data, and age-stratified contact matrices.

Agents should be created outside the network, then assigned to groups and
networks using explicit rules. For example, schools may primarily contain
children, young adults, and staff; a stochastic block model, Erdős-Rényi graph,
or contact-matrix method can then generate contacts within each school.

Adults may be assigned workplace networks with random mixing during one period
of an outbreak, then altered schedules during another period, such as restrictions
preventing unvaccinated staff from working in particular living quarters
experiencing an outbreak or with vulnerable populations.

### Network counterfactuals with a fixed population

An important use case is to hold the population fixed while changing the
counterfactual network. The same agents, attributes, households, locations, and
other population properties should be reused across scenarios; only the
assignments, relationships, or contact rules would change for these experiments.

For example, simulations might use the same people and workplaces but compare:

- random workplace mixing versus age-assortative mixing;
- observed school assignments versus geographically optimized assignments;
- a household-only network versus household plus workplace contacts;
- the observed workplace network versus a network with reduced clustering;
- the same population before and after a schedule-based intervention;
- different contact structures while keeping age, vaccination, and vulnerability
  distributions unchanged.

Or another example, during an outbreak in the surrounding community, a facility could
compare two staffing strategies using the same residents and staff:

- a targeted strategy assigns vaccinated staff to wings or rooms containing
  vulnerable residents and keeps unvaccinated staff in other assignments;
- an unrestricted strategy allows any staff member to be assigned to any wing or
  part of the facility.

The counterfactual network changes staff-to-resident and staff-to-location edges,
but does not change who lives in the facility, the residents' vulnerability
attributes, or the available staff. This allows the model to estimate the impact
of the staffing strategy itself rather than the impact of a different synthetic
population.

This is different from a population counterfactual, where the people,
attributes, household composition, or locations also change. The system should
make the distinction explicit and provide stable population identifiers so that
outcomes can be compared person by person across network scenarios.

Each scenario should record which parts were held fixed and which changed. For
example:

```text
fixed:    agents, ages, households, locations, vaccination status
changed:  workplace assignments, workplace edges, contact intensity
result:   compare transmission under different workplace structures
```

The system should be data-agnostic: census, mobility, contact, and subject-matter
expert estimates should use the same input interfaces. Record data sources,
transformations, assumptions, and random seeds for each generated population.

Counterfactual networks should be a first-class workflow rather than an
ad-hoc copy-and-edit operation. A baseline population and its fixed properties
should be immutable for the duration of a scenario set. Each scenario should
be derived from that baseline through a declared transformation, such as
rewiring a layer, changing group assignments, applying an intervention, or
switching between network and settings-based mixing.

The scenario API should make it possible to:

- branch several network scenarios from one population without accidentally
  mutating the baseline or another scenario;
- reuse immutable layers, such as households, while replacing only the layer
  under study;
- preserve stable agent, location, group, and edge identifiers where the
  corresponding entities are intended to remain comparable;
- apply the same disease initialization, demographic events, intervention
  schedule, and named random streams across paired scenarios when requested;
- declare whether a change is structural, temporal, behavioral, intensity-based,
  or transmission-specific;
- calculate and serialize a machine-readable diff of added, removed, restored,
  rewired, activated, deactivated, and reweighted contacts;
- reject changes that modify a declared fixed component unless the user
  explicitly opts into a population counterfactual;
- compare outcomes at the individual, group, location, layer, and population
  levels, including uncertainty across repeated runs.

For example, a scenario specification could be represented conceptually as:

```text
baseline: observed_population_v3
fixed: people, age, vaccination, households, locations
transformations:
  - replace_layer: workplace
    method: age_assortative
  - scale_contact_intensity: workplace = 0.75
shared_randomness: population, households, disease_initialization, transmission
scenario_randomness: workplace_generation
outputs: infections_by_age, infections_by_workplace, edge_diff, costs
```

Scenario construction should validate that the generated network still meets
its declared constraints and should report unintended changes in population
composition, degree distributions, group sizes, geographic allocation, or
other quantities that were meant to remain fixed. This guards against a common
failure mode in which a supposedly network-only intervention silently creates a
different synthetic population.

### Interchangeable data sources

Similar model input may be available from several sources. The network
generation code should depend on a common data concept or schema, not on one
particular API, provider, or file format.

For example, workplace size might come from an employment survey, an
administrative dataset like those available from the bureau of labor
statistics, or an estimate supplied by a subject-matter expert. Those
sources may use different column names, geographic resolutions, time periods,
missing values, size bands, and levels of uncertainty, but they
should be convertible to the same internal representation:

```text
workplace_size_distribution
  geography: county
  reference_time: 2025
  categories: [1-5, 6-10, 11-25, 26-49, 50-99, 100+]
  proportions: [...]
  uncertainty: ...
  source: ...
```

The generator should not need to know whether this came from a business
registry or an expert estimate. A source adapter should handle parsing, unit
conversion, geographic mapping, category mapping, band boundaries, and missing
values before the data reach the generator.

When two sources describe the same concept, the model should document which
source takes precedence or how the sources are combined. It should also retain
the source identity, reference period, transformation steps, assumptions, and
uncertainty so that two simulations using different sources can be compared.

### Proxies and alternative data sources

The required data may not exist at the geographic, demographic, or temporal
resolution needed by a model. In that case, the system should allow a proxy or
alternative source rather than requiring the generator to stop or silently
invent a value.

For example:

- employment counts may be used as a proxy for workplace size when a direct
  workplace-size distribution is unavailable;
- mobility flows may be used to estimate likely contact between locations when
  person-level co-location data are unavailable;
- data from a nearby or similar region may be used when local data are missing;
- an earlier data release may be used when current data are unavailable;
- subject-matter expert estimates may be used when no measurement exists.

A proxy is an assumption, not an equivalent observation. The input adapter
should record the original data concept, the proxy used, the transformation or
mapping, the reason it was selected, and an uncertainty or sensitivity range.
Scenario configuration should make it possible to replace the proxy when a
better source becomes available and to compare results using different proxies.

This should apply to household composition, age-specific contact rates, school
enrollment, workplace participation, mobility flows, healthcare capacity, and
other inputs. Switching from one source to another should require changing a
configuration or adapter, not rewriting the population or network generator.

Advanced methods may include:

- matrix re-weighting and proportional fitting, including iterative proportional
  fitting, generalized regression estimation, and maximum/cross entropy;
- combinatorial optimization, including simulated annealing and greedy search;
- sequential conditional methods, including CART, predictive mean matching, and
  Bayesian networks;
- deep generative methods, including GANs, VAEs, and normalizing flows.

## Loading, storing, and hydration

Support reading populations and networks from agent lists, edge lists, group
memberships, and other compact forms. Support connecting group memberships to
network generators for counterfactual scenarios and target statistics per group.

Generated networks should be reusable across scenarios, batch trials, and
calibration/forward-simulation phases. For example, batch trials may use the
same household, school, and workplace networks while varying only the
transmission seed.

Define validation for missing agents, stale references, invalid layers,
duplicate edges, invalid intervals, and incompatible edge attributes. Version
the input schema and serialized network format.

## Event engine mechanics

Largely already handled by Ixa, the `network` module specifies whether contact
events are scheduled, edge-state changes, or both.

Required behaviors include 
- per-edge or per-contact hazard rates;
- forecasted edge formation and deletion; 
- gathering cancellation; 
- rescheduling after interventions;
- Poisson thinning when contact rates fall;
- efficient reassessment when contact rates rise

Isolation and quarantine may reduce available contacts. Masking may leave an
edge structurally present while reducing its transmission multiplier. These
should be distinct operations.

Dynamic generation may use MCMC, endpoint swapping, or other rewiring techniques. Provide
policies for avoiding duplicates and self-loops when appropriate, and for allowing or rejecting
reformation of recently deleted edges. For example, one-time sexual
partnerships may repeatedly be assigned to high-degree agents if the generator
does not remember recent partners. Whether that repetition is allowed should be
a generator policy, not an implicit storage rule.

## Interventions on networks

Distinguish structural, activity, intensity, and transmission changes:

- add or remove an edge;
- mark an edge or layer inactive;
- reduce contact intensity;
- change an agent's availability;
- change group membership or schedules;
- change transmission through masking or vaccination;
- change future edge generation.

For example, quarantine may make workplace edges inactive while leaving
household edges active. Masking may leave an edge active while reducing its
transmission multiplier. Social distancing may reduce contact intensity without
removing the relationship. These should not all be represented as an edge with
zero weight.

Examples include isolation and quarantine, school closure, masking, social
distancing, contact bubbles, school/workplace cohorting, and reduced partnership
seeking during awareness campaigns or high prevalence, as observed in MSM
networks during the 2022 monkeypox outbreak.

Other examples include changing work schedules so unvaccinated staff do not
enter living quarters with an outbreak, or protecting vulnerable residents from
unvaccinated staff during a circulating outbreak.

Contact tracing should consume network and observation APIs. It should support
forward tracing first, then backward tracing, recall limits, tracing delays,
capacity caps, public-health tracing based on recalled contacts, app-based
tracing based on a different phone/proximity network, and isolation,
quarantine, and pre- or post-exposure vaccination.

Trigger-based interventions should define what is observed and when it is
evaluated. Hospitalizations might temporarily close workplaces or schools,
isolate a hospital wing, or restrict a congregate living facility. Define when
and how the original network is restored.

## Outputs, analysis, and diagnostics

For each infection where available, retain infector and infected agent, edge or
contact identifier, layer and setting, contact and infection time, relevant
edge attributes, and whether the contact was observed or latent.

This supports secondary-case distributions, over dispersion, generation and
serial intervals, cluster sizes, and transmission attribution.

Record network statistics at generation time and over time, formation and
dissolution timing, transmissions by layer and setting, successful and rejected
attempts, active/inactive edge counts, intervention effects, generator failures,
and target-statistic errors.

Provide hooks for an interactive workbench with network views by layer,
attribute filtering, high-degree-node views, temporal statistics, temporal
transmission and intervention displays, and MCMC chains for ERGMs or stochastic
block models. These should be output and visualization hooks, not dependencies
of core network storage.

## Observation and inference

The observed network is not necessarily the true network. An observation layer
should simulate sampling bias, recall error, missing edges and people, reporting
delays, false positive contacts, degree-dependent observation, setting-specific
observability, and uncertain edge dates.

For example, contact tracing may observe recalled household and workplace
contacts but miss casual community contacts. An app may observe a proximity
network different from the human-recall network.

Clarify whether fitting supports simulated observations only, likelihood
evaluation, simulation-based inference, posterior network samples, or joint
inference of network and epidemic parameters.

## Scale, determinism, and provenance

Define target population sizes, edge counts, event rates, memory limits,
serialization sizes, and batch-throughput expectations. Possible strategies
include compact adjacency storage, lazy contacts, streamed temporal history,
spatial partitioning, and separate local networks coupled by travel edges.

Reproducibility should include network snapshots and versioning, a hash of every
network used by a run, generator configuration and random seeds, source-data
identifiers and transformations, dynamic edge history, and deterministic replay
independent of transmission random draws.

Metapopulation coupling should support independent transmission, intervention,
and network parameters per patch. Travel edges may move agents between patches
and return them later. Zero coupling should reproduce independent single-patch
results.

## Later implementation: agent lifecycle and network membership

People and other agents can enter, change membership in, and "leave" a simulation
while it is running. This is a later implementation area, after the core network
representation, generation, event, and intervention pieces are established.
The population or demographic module should own the event that creates or
removes an agent; the network module should provide the operations that add the
agent to networks, update its relationships, and stop its future contacts.

### Births and newborn agents

A birth should be treated as a sequence of coordinated events:

1. The population module creates a new agent with a new, never-reused stable
   identifier, birth time, and initial attributes.
2. The demographic or maternal-health module records the mother and, where
   appropriate, another parent or caregiver.
3. The network module adds the newborn to relevant networks and locations.
4. A maternal-child relationship is created with a start time and relationship
   type. This relationship may be directed, because the mother or caregiver is
   the source of care or contact.
5. Household, facility, and other contacts are created according to the model's
   rules. The newborn should not receive historical contacts from before birth.
6. Disease, immunity, and other agent-state modules initialize the newborn's
   state.

When relevant for modeling, the simulated maternal-child relationship should be
explicit rather than inferred only from shared household membership. It may 
need attributes such as caregiver role, start time, end time, contact 
intensity, and other modeled relationships including those relevant for
vertical transmission. A newborn may have multiple caregivers.

### Other ways agents enter

The same lifecycle interface may be extended support agents entering through mechanisms
other than birth, including movement into the modeled geographic
area, recruitment into a workplace, school, hospital, or congregate facility,
transfer from another modeled patch, importing an agent from a pre-existing
population, and re-entry after a period outside the modeled system.

The model must distinguish a new agent from an existing agent who temporarily
moves between locations. A traveler moving from one patch to another keeps the
same identifier and agent state; an agent newly entering the modeled
population receives a new identifier and an explicit entry time. The network
module should add new agents only to relationships that begin at or after their
entry time unless historical relationships are explicitly supplied.

### Death, exit, and removal

Death, transfer, and administrative removal are different events
and should not all be represented by deleting an entity immediately.

When an agent dies or exits the modeled population, the system may:

- record the event type and time;
- mark the agent unavailable for ordinary future contacts;
- cancel or invalidate future edge-formation and contact events involving the
  agent;
- remove the agent from current households, workplaces, schools, locations, and
  capacity counts;
- make current contact edges inactive or remove them according to a documented
  policy;
- retain historical edges when they are needed for transmission trees,
  contact-tracing analysis, or reproducibility;
- preserve the identifier so that it is never reused for a different agent.

Death does not always mean that an agent can no longer generate transmission
opportunities. For some diseases, including Ebola, a person who dies while
infectious may remain infectious after death for a period of time. The model
should therefore distinguish demographic status from epidemiological state.

For example, when a person dies from Ebola, ordinary household, workplace, and
school contacts should end, but a post-mortem-care or burial layer may remain
active for several days. Contacts involving healthcare workers, family members,
or funeral attendees can then generate transmission opportunities according to
the pathogen's post-mortem infectiousness and the type of contact. After the
post-mortem infectiousness window ends, those edges should become inactive and
the body should no longer generate transmission opportunities.

When a resident dies in a hospital from a disease without post-mortem
infectiousness, the resident should no longer generate contacts or occupy a bed,
but historical staff-resident edges should remain available for analyzing
transmissions before death. When a staff member transfers to another facility,
the person should keep the same identifier while old facility edges end and new
facility edges begin.

The API should make current and historical queries distinct. A current-neighbor
query should not return a deceased or exited agent as an ordinary active
contact. A pathogen-aware or post-mortem query may return a deceased agent when
the agent remains infectious and the contact layer permits exposure. A historical
query should be able to find relationships that existed during a specified time
interval.

### Lifecycle invariants

The design should define and test that:

- an agent cannot have a contact before its entry time;
- an agent cannot have an ordinary active contact after its death or exit time;
- a deceased agent may generate contacts only through explicitly modeled
  post-mortem layers and only during its post-mortem infectiousness window;
- scheduled events referencing an unavailable agent are safely handled;
- removing an agent updates location occupancy and resource capacity;
- moving an agent changes memberships without creating a duplicate agent;
- historical relationships remain reproducible when current edges are cleaned
  up;
- snapshots and replay apply agent creation and removal in a deterministic order.

## Validation scenarios

These examples should become acceptance tests:

- two-agent deterministic transmission through one edge;
- the same pair in household and workplace layers without double counting;
- an edge formed during an infectious period;
- quarantine suspending workplace but not household contacts;
- masking reducing transmission without deleting an edge;
- school closure reducing school contacts while increasing daycare contacts;
- a hospital capacity limit forcing transfer to another facility;
- post-mortem contacts transmitting Ebola after death and ending when the
  post-mortem infectiousness window closes;
- tracing from an observed network different from the true network;
- replaying a dynamic network with the same network seed but different
  transmission seeds;
- two patches with zero coupling producing independent single-patch results.
