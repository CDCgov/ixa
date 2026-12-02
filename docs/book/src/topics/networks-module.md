# Networks

The `network` module will need several methods to handle a variety of functionalities for network entities in Ixa. At a high level, these functionalities map to the following themes:

- Network representation
- Generation and calibration
- Loading, storing, and hydration
- Event engine mechanics
- Interventions on the network
- Output, analysis, and diagnostics
- Observation and inference
- Scale and provenance

## Network representation

- Graph type
  - The network module should allow users to create a network entity with strict rules about the kinds of edges permissible. Typically network packages allow users to specify between networks that allow for:
    - undirected / bidirectional vs. directed edges
    - single vs. multiple / parallel edges
    - unweighted vs. weighted edges
    - self loops allowed vs. no self loops
  - a mixture of edge types in a network makes it more challenging to verify that network generators and rewiring algorithms work appropriately as many expect certain kinds of edges to not be accepted

- Edge attributes
  - duration
  - intensity or weight, i.e. to differentiate between being in proximity vs. skin-to-skin contact, different kinds of partnerships have different transmission risks
    - in sexual networks different sex acts carry different transmission potential
  - contact setting
  - multiple or parallel edges
  > While related, multiple or parallel edges are different from weighted edges. In particular, consider the scenario where we have a multilayer network where nodes are in contact in multiple layers or (sub)networks. We may want to collapse this information into a single network layer for efficiency. In this case, it will be important to know and keep track of the different layers in which nodes are currently in contact. One approach would be to allow for multiple edges to exist in the graph, with each edge containing information about the specific layer the edge belongs to. This way, interventions and network analytics can be performed on a specific network layer directly. Weighted edges on the other hand are useful if we want to model heterogeneous contact rates between different pairs of nodes.

- Layered networks
  - Per layer transmission parameters
  - Per layer controls and parameters to define interventions to support strategies involving targeted interventions
  - Example: A layer for households, schools, workplaces, community spaces, healthcare settings, and functionality to calculate network statistics in different layers. In sexual network models layers may represent different relationship types: long term, casual, and one time partnerships.

- Temporal networks
  - Represented as edges with defined intervals for creation and deletion. Edge creation and deletion recorded for each time the edge is created.
  - Generated from event plans that are forecasted. For many dynamic network algorithms like ERGMs, an MCMC-like of process is run for each edge or group of edges forecasted to fit the target network statistics as the network changes over time.

- Hypergraphs or group based contacts
  - For gatherings, classrooms, households, etc., where contact patterns reflect homogeneous mixing
  - The settings module likely already covers this functionality. We need to work through examples that where some contact settings model transmission events with the settings module and other contact settings use the networks. It's possible that we want a mixture of this even within a contact setting. For example, we model some smaller schools as a homogeneously mixed setting with the settings module, but other larger schools are implemented as networks with non-homogeneous mixing. These patterns may be dynamic to interventions.

- Bipartite networks for person-location structure
  - locations as nodes that carry their own state
    - parameters for shared air, fomite contamination, ventilation, occupancy
  - the concept of occupancy in a particular setting or location is highly relevant for realistic models exploring strategies of limited resources
    - e.g., only so many beds in a given hospital, how this affects staffing needs; using empty rooms for quarantine and having to arrange transportation across facilities when no space is available. Global measures of resources like this vs local measures produce different estimates of needs.

- Lazy or implicit contact generation
  - rather than starting with a network, contacts drawn on demand from a contact process and added to a network
    - limited use and can be challenging to use while fitting to realistic contact data - naive contact generation creates implicit network structure that has ordering and sometimes clustering effects
    - Poisson rate per agent edge-Markovian on/off instead of being kept in memory to keep memory flat at large population sizes

## Network generation and calibration

- Native generators or connections to generators for mathematical network models
  - random networks, including
    - Erdos-Renyi
    - Regular lattice networks
    - small world networks (1D, maybe 2D)
    - scale-free networks
    - Exponential random graph models
    - configuration model methods (uses a specified degree distribution)
  - degree-corrected methods
  - spatial and gravity models
  - co-location models (see bipartite networks)
  - k nearest neighbors with thres)holding
  - clustered networks and methods to cluster existing networks
  - activity driven networks
  - attribute assortative networks for homophily

- Native or connections to common network statistics
  - degree distribution
  - mean and variance of degree distribution (first moment)
  - mean and variance of second moment of degree distribution
  - giant connected component
  - number of components
  - network assortativity
  - clustering measures (global, local)
  - transitivity
  - modularity or community structure

- Calibration tools to tune a generator to match target statistics
  - connections to ABC-SMC, MCMC methods
  - ability to turn on/off network calibration during transmission simulation - some dynamic gneration methods require MCMC like methods to run to choose the next edge

- Robust methods for synthetic population generators, though this may live in Python instead if easier (speed in Rust is an advantage)
  - synthetic populations modeling where people live and their contact networks
    - households and living quarters, including congregate settings
    - workplaces
    - schools
    - community spaces
    - informed by a combination of census data and other contact data, including co-location and mobility patterns, contact matrices by age
    - modeled with timed itineraries or weights per setting
    - day of week changes in contact patterns
    - mobility models with mobility flow data or co-location data
  - data agnostic - able to switch between data sources including educated estimates from SMEs
  - methods to auto document data sources for each synthetic population and network
  - in practice this means using a combination of mathematical network generators to help construct different networks for each contact setting
    - agents are created outside of the network and then rules are determined for which networks they participate in and how
    - e.g., schools are primarily for children, young adults, and staff so methods to determine who participates in them and then a stochastic block model, ER graph, or contact matrix method to create edges within each school
    - adults in workplaces with random mixing during one time period, altered network patterns during another period like contact restrictions for unvaccinated staff in nursing or congregate settings
  - advanced generator methods in combination with mathematical models
    - Matrix re-weighting and proportional fitting (first to implement)
      - Iterative proportional fitting (used by FRED)
      - Generalized Regression Estimator
      - Maximum Entropy / Cross Entropy
    - Combinatorial Optimization
      - Simulated annealing
      - Greedy search / hill climbing
    - Sequential Conditional Methods / Probabilistic
      - Classification and regression trees (CART)
      - Predictive Mean Matching
      - Bayesian Networks
    - Deep Generative Machine Learning
      - Generative Adversarial Networks (GANs)
      - Variational Autoencoders (VAEs)
      - Normalizing Flows

## Loading, storing, hydration

- reading in populations and networks from agent lists and edge lists (or other compact forms) to generate agents with pre-defined contact networks
- reading in agent lists with group memberships and connecting them to network generators to explore counterfactual contact scenarios and network target statistics per group
- storing generated networks for multiple scenario simulation
- storing generated networks for running batch trials of the same scenario (e.g. different seed for transmission dynamics, but same networks) to cut down on loading / generating the same networks
- storing generated networks for calibration to data in one phase and then forward simulation of multiple scenarios

## Event engine mechanics

- strategic approaches to forecasting, rescheduling, and Poisson thinning to account for isolation, quarantine, and other interventions that alter who is available as a contact for potential transmission
  - when to reassess majoring rates for events that increase contact
- per edge hazard rates
- edge formation and deletion as forecasted events (not necessarily transmission events) for dynamic networks
  - some dynamic network models, including ERGMs utilize a fitting process like MCMC to ensure that as each new edge is added, network target statistics continue to match, generating, a list of candidate edges and selecting the best fit (costly in time)
  - other dynamic network models generate network changes through rewiring of multiple edges, often swapping endpoints of edges (can avoid need of MCMC, still can take a long time depending on target statistics and acceptance rates)
  - methods to avoid multiple or parallel edges for the same network layer
  - methods to avoid reforming the same edge after deletion event - this can be common for high degree nodes or if the pool available agents is small; sometimes it makes sense to repeat the edge, but often it just means the method needs information about history to reject recent edges
    - observed in sexual network models with one time partnerships, more repeated one time partnerships in methods that don't have information about past edges

## Interventions on networks

- per layer intervention parameters
- timed interventions altering networks
  - isolation and quarantine changes contacts temporarily
  - Poisson thinning or other methods to alter transmission events during these periods, and return rates after completion
  - imperfect interventions, school closure means highly reduced contact between children at school but often compensated by children going to shared daycare or other ways to spend that time together
- Masking or making edges inactive so that transmission is only possible when edges are active
- Contact tracing as a module that runs on network entities
  - forward and backward tracing (start with forward)
  - recall limits
  - tracing delays
  - capacity caps
  - traditional tracing with public health staff vs app based that may work on a different network (phone generated vs human recall)
  - isolation, quarantine, vaccination (pre and post exposure)
- trigger based interventions that alter contact networks
  - interventions triggered by observed prevalence
    - temporarily closing settings like workplaces or schools based on hospitalizations
    - isolating settings like a wing in a hospital or congregate living facility
  - when to lift interventions and restore networks
- behavioral response coupled to epidemic state
  - social contact bubbles
  - cohorting in schools and workplaces
  - social distancing (limits on number of people per setting)
  - self reduction in partnership seeking due to awareness campaigns and high prevalence rates (observed in MSM networks during 2022 monkeypox outbreak)
- changing contact networks based on risk profiles
  - altering work schedules so unvaccinated staff are not exposed to living quarters with an outbreak
  - altering work schedules so vulnerable residents not exposed to unvaccinated staff during a circulating outbreak

## Outputs, analysis, and diagnostics

- Full transmission tree capture with edge, layer, and setting attached to every infection
  - secondary case distribution, over dispersion, generation interval, serial interval, and cluster sizes are computed
- recorded network statistics for analysis and diagnosis of generation methods
  - if dynamic, recorded over time with formation and dissolution timing
- number and fraction of transmission events attributable per layer, number of successes and rejections
- hooks to an interactive workbench for diagnostics through visuals
  - a common example benchwork to pull methods from for network visualization and diagnosis
  - network visuals by layer
  - filtering by agent attributes, including person properties or network properties (visualize connections for high degree nodes)
  - temporal network statistics
  - temporal transmission dynamics
  - temporal intervention events (number of people being contact traced, vaccinations delivered, etc. - not network module specific)
  - MCMC chains for calibrating network generating parameters for methods like ERGMs or stochastic block models, etc.

## Observation and inference

- specific to inference using network information an outbreak data, maybe extended to joint inference
- an observation layer that separates the true network from the observed one, with sampling bias, recall error, and missing edges, so tracing and surveillance data can be simulated realistically (or as scenarios)
- hooks between fitting methods and observation layer

## Scale and provenance

- reproducibility with networks
  - network snapshotting and versioning, hash recorded with each run so any result can be tied to the exact network that produced it
  - edge formation and dissolution for reproducing simulations on dynamic networks
- spatial partitioning of larger networks
  - might be useful for parallel execution in very large networks
- metapopulation coupling, where travel edges connect separate local networks and return agents over time (if necessary), but otherwise patches are modeled independently
  - independent parameters for transmission, interventions, and network patterns
  - zero coupling should reproduce independent single patch results
