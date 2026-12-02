# Networks

The `network` module will represent contact relationships used by agent-based
transmission models. It should support networks supplied by data and networks
generated synthetically when data are incomplete.

This document intentionally keeps concrete examples. Each example should
eventually become an API requirement, an acceptance test, or a documented
non-goal.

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
- no-self-loop and duplicate-edge validation;
- add, remove, update, query, and iterate operations;
- active/inactive edge state;
- scheduled edge formation and dissolution;
- layer-aware contact queries for transmission;
- loading and storing populations and edge lists;
- deterministic snapshots and replay;
- basic network statistics and validation reports;
- intervention hooks.

Later implementation:

- hypergraphs and bipartite person-location networks;
- lazy or implicit contact generation;
- synthetic population generation;
- dynamic rewiring and calibration during simulation;
- partitioning and metapopulation coupling;
- observation and inference models.

Research roadmap:

ERGMs, ABC-SMC, MCMC calibration, GANs, VAEs, normalizing flows, and other
advanced inference or generative methods should use stable network and
generator interfaces rather than define the core network API.

## Network representation

### Network invariants

When a network is created, it should declare strict rules about permissible
edges:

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

Intensity must have a defined meaning. It might represent contact frequency,
time in proximity, or a transmission multiplier; those are not interchangeable.
The transmission module must define how edge data combine with infectiousness,
susceptibility, and other modifiers.

For example, proximity and skin-to-skin contact can have different transmission
risks. In sexual networks, different sex acts can carry different transmission
potential.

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
hazards, are combined into one hazard, or are deduplicated before transmission.

### Temporal networks

Temporal networks should represent edge formation and dissolution as explicit
state changes or intervals. Specify whether intervals are open, closed, or
half-open; whether an active edge can be updated; whether history is retained;
how deleted edges can be recreated; how future events are cancelled; and how
network history is replayed independently of transmission randomness.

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
can change which representation is active.

### Bipartite person-location networks

Person-location networks should support locations as nodes with their own state,
including shared-air or fomite contamination, ventilation, occupancy, capacity,
location type, and geographic area.

Capacity matters for realistic resource strategies. For example, a hospital may
have only a fixed number of beds, quarantine rooms, or staff. Using an empty
room for quarantine may require moving people or transporting them to another
facility. Distinguish global resource limits from local limits.

### Lazy or implicit contact generation

Some models should draw contacts on demand rather than store the complete
network. Options include a contact process, a Poisson rate per agent, an
edge-Markovian on/off process, or a temporary cache.

These are not equivalent. Naive on-demand generation can create ordering and
clustering artifacts and can be difficult to fit to observed contact data. The
chosen process must document its implied network structure and reproducibility.

## Network generation and calibration

### Generators

Native generators or integrations may include:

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

Provide or integrate with degree distributions, mean and variance of degree,
higher moments, giant connected component, number of components, assortativity,
local and global clustering, transitivity, modularity, and community structure.
Provide layer-specific and time-specific versions where applicable.

Use precise terminology: the mean and variance of degree are different from
the first and second raw moments.

### Calibration

Calibration tools should tune generator parameters to target statistics or
observations. Possible methods include ABC-SMC, MCMC, simulated annealing,
greedy search, and proportional fitting.

Distinguish calibration before a simulation, calibration during dynamic network
generation, calibration jointly with transmission parameters, and calibration
against an observed incomplete network.

For expensive methods such as ERGMs, calibrate once, store the resulting network
or parameters, and run many forward simulations without repeating calibration.

### Data-informed synthetic populations

Synthetic populations may model where people live and how they contact one
another through households and living quarters, congregate settings,
workplaces, schools, community spaces, healthcare settings, timed itineraries,
setting-specific contact weights, day-of-week changes, mobility flows,
co-location data, and age-stratified contact matrices.

Agents should be created outside the network, then assigned to groups and
networks using explicit rules. For example, schools may primarily contain
children, young adults, and staff. A stochastic block model, Erdős-Rényi graph,
or contact-matrix method can then generate contacts within each school.

Adults may be assigned workplace networks with random mixing during one period,
then altered schedules during another period, such as restrictions preventing
unvaccinated staff from working in particular nursing-home living quarters.

The system should be data-agnostic: census, mobility, contact, and subject-matter
expert estimates should use the same input interfaces. Record data sources,
transformations, assumptions, and random seeds for each generated population.

Advanced methods may include:

- matrix reweighting and proportional fitting, including iterative proportional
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

Specify whether the network emits contact opportunities, edge-state changes, or
both. It should not directly own infection state.

Required behaviors include per-edge or per-contact hazard rates, forecasted edge
formation and deletion, event cancellation and rescheduling after
interventions, Poisson thinning when contact rates fall, deterministic replay,
and efficient reassessment when contact rates rise. Define event ordering when
an edge change and transmission attempt occur at the same time.

Isolation and quarantine may reduce available contacts. Masking may leave an
edge structurally present while reducing its transmission multiplier. These
should be distinct operations.

Dynamic generation may use MCMC, endpoint swapping, or other rewiring. Provide
policies for avoiding duplicates and self-loops, and for allowing or rejecting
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

Examples include isolation and quarantine, school closure, masking, social
distancing, contact bubbles, school/workplace cohorting, and reduced partnership
seeking during awareness campaigns or high prevalence, as observed in MSM
networks during the 2022 mpox outbreak.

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

This supports secondary-case distributions, overdispersion, generation and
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

## Validation scenarios

These examples should become acceptance tests:

- two-agent deterministic transmission through one edge;
- the same pair in household and workplace layers without double counting;
- an edge formed during an infectious period;
- quarantine suspending workplace but not household contacts;
- masking reducing transmission without deleting an edge;
- school closure reducing school contacts while increasing daycare contacts;
- a hospital capacity limit forcing transfer to another facility;
- tracing from an observed network different from the true network;
- replaying a dynamic network with the same network seed but different
  transmission seeds;
- two patches with zero coupling producing independent single-patch results.
