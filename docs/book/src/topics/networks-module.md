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

- The network module should allow users to create a network entity with strict rules about the kinds of edges permissible. Typically network packages allow users to specify between networks that allow for:
  - undirected / bidirectional vs. directed edges
  - single vs. multiple / parallel edges
  - unweighted vs. weighted edges
  - self loops allowed vs. no self loops
  - a mixture of edge types in a network makes it more challenging to verify that network generators and rewiring algorithms work appropriately as many expect certain kinds of edges to not be accepted
  > While related, multiple or parallel edges are different from weighted edges. In particular, consider the scenario where we have a multilayer network where nodes are in contact in multiple layers or (sub)networks. We may want to collapse this information into a single network layer for efficiency. In this case, it will be important to know and keep track of the different layers in which nodes are currently in contact. One approach would be to allow for multiple edges to exist in the graph, with each edge containing information about the specific layer the edge belongs to. This way, interventions and network analytics can be performed on a specific network layer directly. Weighted edges on the other hand are useful if we want to model heterogeneous contact rates between different pairs of nodes.

- Layered networks
  - Per layer transmission parameters
  - Per layer controls and parameters to define interventions to support strategies involving targeted interventions
  - Example: A layer for households, schools, workplaces, community spaces, healthcare settings, and functionality to calculate network statistics in different layers. In sexual network models layers may represent different relationship types: long term, casual, and one time partnerships.

- Temporal networks
  - Represented as edges with defined intervals for creation and deletion. Edge creation and deletion recorded for each time the edge is created.
  - Generated from event plans that are forecasted. For many dynamic network algorithms like ERGMs, an MCMC-like of process is run for each edge or group of edges forecasted to fit the target network statistics as the network changes over time.

- Hypergraphs or group based contacts
  - The settings module likely already covers this functionality. We need to work through
  - For gatherings, classrooms, households, etc.
  - The settings module

## Interventions on networks

- Masking or making edges inactive so that transmission is only possible when edges are active.
