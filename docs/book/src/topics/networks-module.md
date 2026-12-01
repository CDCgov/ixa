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

    > While related, multiple or parallel edges are different from weighted edges. In particular, consider the scenario where we have a multilayer network where nodes are in contact in multiple layers or (sub)networks. We may want to collapse this information into a single network layer for efficiency. In this case, it will be important to know and keep track of the different layers in which nodes are currently in contact. One approach would be to allow for multiple edges to exist in the graph, with each edge containing information about the specific layer the edge belongs to. This way, interventions and network analytics can be performed on a specific network layer directly. Weighted edges on the other hand are useful if we want to model heterogeneous contact rates between different pairs of nodes. 