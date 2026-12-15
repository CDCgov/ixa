//! Contact networks.
//!
//! A network is a set of edges (directed by default, or undirected with `undirected`)
//! over one entity type, split into layers.
//! [`define_network!`](crate::define_network) declares one: an enum whose variants are the
//! layers (households, schools, ..) or a unit struct for a single layer, with an optional
//! per-edge data type. Each entity has at most one edge per neighbor per layer, and no
//! edge to itself. Edges are read as borrowed slices and sampled in place.
//!
//! ```
//! use ixa::prelude::*;
//!
//! define_entity!(Person);
//! define_network!(Contact, Person, layers = { Household, School }, data = f64);
//!
//! let mut context = Context::new();
//! let p1 = context.add_entity(with!(Person)).unwrap();
//! let p2 = context.add_entity(with!(Person)).unwrap();
//! context.add_edge_bidi(Contact::Household, p1, p2, 1.0).unwrap();
//! context.add_edge(Contact::School, p1, p2, 0.5).unwrap();
//!
//! let mut total_rate = 0.0;
//! for &layer in Contact::ALL {
//!     for edge in context.get_edges(layer, p1) {
//!         total_rate += edge.data;
//!     }
//! }
//! assert_eq!(total_rate, 1.5);
//!
//! // A view of one layer: its edge count and every edge with its source.
//! let household = context.get_layer(Contact::Household);
//! assert_eq!(household.edge_count(), 2);
//! let pairs = household.iter().filter(|(source, edge)| *source < edge.neighbor);
//! assert_eq!(pairs.count(), 1);
//!
//! context.clear_layer(Contact::School);
//! assert_eq!(context.get_degree(Contact::School, p1), 0);
//! assert_eq!(context.get_degree(Contact::Household, p2), 1);
//! ```

pub mod edge;
pub mod generators;
mod network_store;
mod registry;
mod storage;
mod view;

pub use edge::Edge;
use network_store::{NetworkPlugin, NetworkStorage};
use rand::Rng;
pub use registry::Network;
#[doc(hidden)]
pub use registry::{
    initialize_network_id, register_network, AnyEdgeData, EdgeDataProbe, FloatEdgeData,
};
use storage::LayerStorage;
pub use view::LayerView;

use crate::context::Context;
use crate::entity::{ContextEntitiesExt, Entity, EntityId};
use crate::error::IxaError;
use crate::random::{ContextRandomExt, RngId};
use crate::ContextBase;

/// The two directions removed by `remove_edge_bidi`: `(a -> b, b -> a)`.
type EdgePair<N> = (
    Edge<<N as Network>::Entity, <N as Network>::Data>,
    Edge<<N as Network>::Entity, <N as Network>::Data>,
);

/// The data replaced by `add_or_update_edge_bidi`: `(a -> b, b -> a)`, `None` for a
/// direction that was added.
type PreviousData<N> = (Option<<N as Network>::Data>, Option<<N as Network>::Data>);

// The rules are enforced here; `ContextNetworkExt` documents them.
impl<N: Network> NetworkStorage<N> {
    fn add_edge(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<(), IxaError> {
        if N::UNDIRECTED {
            self.add_edge_bidi(layer, from, to, data)
        } else {
            Self::insert_edge(self.layer_mut(layer), from, to, data)
        }
    }

    /// The single-direction rules, on a layer resolved by the caller.
    fn insert_edge(
        storage: &mut LayerStorage<N::Entity, N::Data>,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<(), IxaError> {
        if from == to {
            return Err(IxaError::CannotMakeEdgeToSelf);
        }
        N::validate(&data)?;
        storage.add_edge(from, Edge { neighbor: to, data })
    }

    fn add_edges(
        &mut self,
        layer: N,
        edges: impl IntoIterator<Item = (EntityId<N::Entity>, EntityId<N::Entity>, N::Data)>,
    ) -> Result<(), IxaError> {
        if N::UNDIRECTED {
            return self.add_edges_bidi(layer, edges);
        }
        let edges = edges.into_iter();
        let mut batch = self.layer_mut(layer).batch(edges.size_hint().0);
        for (from, to, data) in edges {
            if from == to {
                return Err(IxaError::CannotMakeEdgeToSelf);
            }
            N::validate(&data)?;
            batch.push(from, Edge { neighbor: to, data })?;
        }
        batch.commit()
    }

    fn add_edges_bidi(
        &mut self,
        layer: N,
        edges: impl IntoIterator<Item = (EntityId<N::Entity>, EntityId<N::Entity>, N::Data)>,
    ) -> Result<(), IxaError> {
        let edges = edges.into_iter();
        let mut batch = self
            .layer_mut(layer)
            .batch(edges.size_hint().0.saturating_mul(2));
        for (a, b, data) in edges {
            if a == b {
                return Err(IxaError::CannotMakeEdgeToSelf);
            }
            N::validate(&data)?;
            batch.push(
                a,
                Edge {
                    neighbor: b,
                    data: data.clone(),
                },
            )?;
            batch.push(b, Edge { neighbor: a, data })?;
        }
        batch.commit()
    }

    fn add_edge_bidi(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<(), IxaError> {
        if a == b {
            return Err(IxaError::CannotMakeEdgeToSelf);
        }
        N::validate(&data)?;
        let storage = self.layer_mut(layer);
        if storage.position(a, b).is_some() || storage.position(b, a).is_some() {
            return Err(IxaError::EdgeAlreadyExists);
        }
        storage.push_unchecked(
            a,
            Edge {
                neighbor: b,
                data: data.clone(),
            },
        );
        storage.push_unchecked(b, Edge { neighbor: a, data });
        Ok(())
    }

    fn remove_edge(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
    ) -> Option<Edge<N::Entity, N::Data>> {
        if N::UNDIRECTED {
            self.remove_edge_bidi(layer, from, to)
                .map(|(forward, _)| forward)
        } else {
            self.layer_mut(layer).remove_edge(from, to)
        }
    }

    fn remove_edge_bidi(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
    ) -> Option<EdgePair<N>> {
        let storage = self.layer_mut(layer);
        let forward = storage.position(a, b)?;
        let backward = storage.position(b, a)?;
        // `a != b` (no self-loops), so removing from one list leaves the other position valid.
        Some((
            storage.remove_at(a, forward),
            storage.remove_at(b, backward),
        ))
    }

    fn update_edge(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        update: impl FnOnce(&mut N::Data),
    ) -> Result<bool, IxaError> {
        if N::UNDIRECTED {
            return self.update_edge_bidi(layer, from, to, update);
        }
        let Some(edge) = self.layer_mut(layer).get_edge_mut(from, to) else {
            return Ok(false);
        };
        // Updated on a copy so a rejected value leaves the edge as it was.
        let mut data = edge.data.clone();
        update(&mut data);
        N::validate(&data)?;
        edge.data = data;
        Ok(true)
    }

    fn add_or_update_edge(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<Option<N::Data>, IxaError> {
        if N::UNDIRECTED {
            return self
                .add_or_update_edge_bidi(layer, from, to, data)
                .map(|(forward, _)| forward);
        }
        if from == to {
            return Err(IxaError::CannotMakeEdgeToSelf);
        }
        N::validate(&data)?;
        Ok(Self::upsert(self.layer_mut(layer), from, to, data))
    }

    fn add_or_update_edge_bidi(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<PreviousData<N>, IxaError> {
        if a == b {
            return Err(IxaError::CannotMakeEdgeToSelf);
        }
        N::validate(&data)?;
        let storage = self.layer_mut(layer);
        let forward = Self::upsert(storage, a, b, data.clone());
        let backward = Self::upsert(storage, b, a, data);
        Ok((forward, backward))
    }

    /// Stores `data` on the edge from `from` to `to`, adding the edge if there is none,
    /// and returns the data it replaced. The caller has applied the edge rules.
    fn upsert<E: Entity, D>(
        storage: &mut LayerStorage<E, D>,
        from: EntityId<E>,
        to: EntityId<E>,
        data: D,
    ) -> Option<D> {
        if let Some(edge) = storage.get_edge_mut(from, to) {
            return Some(std::mem::replace(&mut edge.data, data));
        }
        storage.push_unchecked(from, Edge { neighbor: to, data });
        None
    }

    fn update_edge_bidi(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        update: impl FnOnce(&mut N::Data),
    ) -> Result<bool, IxaError> {
        let storage = self.layer_mut(layer);
        let (Some(forward), Some(backward)) = (storage.position(a, b), storage.position(b, a))
        else {
            return Ok(false);
        };
        // Updated on a copy so a rejected value leaves both edges as they were.
        let mut data = storage.get_edges(a)[forward].data.clone();
        update(&mut data);
        N::validate(&data)?;
        *storage.data_at_mut(a, forward) = data.clone();
        *storage.data_at_mut(b, backward) = data;
        Ok(true)
    }
}

// Public API.
pub trait ContextNetworkExt: ContextBase + ContextRandomExt + ContextEntitiesExt {
    /// Adds an edge in `layer` from `from` to `to` carrying `data`. On an undirected
    /// network, adds both directions.
    ///
    /// # Errors
    /// [`IxaError::CannotMakeEdgeToSelf`] if `from == to`; [`IxaError::InvalidEdgeData`] if
    /// [`Network::validate`] rejects `data`; [`IxaError::EdgeAlreadyExists`] if `from`
    /// already has an edge to `to` in this layer (or either direction on an undirected
    /// network).
    fn add_edge<N: Network>(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<(), IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_edge(layer, from, to, data)
    }

    /// Adds an edge in each direction between `a` and `b`, both carrying `data`, or
    /// neither if either direction would fail.
    ///
    /// # Errors
    /// As [`add_edge`](Self::add_edge), checked for both directions first.
    fn add_edge_bidi<N: Network>(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<(), IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_edge_bidi(layer, a, b, data)
    }

    /// Adds every `(from, to, data)` edge in `layer`, or none of them if any would fail.
    /// On an undirected network, adds both directions for each pair. Much faster than
    /// repeated [`add_edge`](Self::add_edge) calls for entities with many edges.
    ///
    /// # Errors
    /// As [`add_edge`](Self::add_edge), also for duplicate edges within the batch, which
    /// on an undirected network includes a pair given in both orders.
    fn add_edges<N: Network>(
        &mut self,
        layer: N,
        edges: impl IntoIterator<Item = (EntityId<N::Entity>, EntityId<N::Entity>, N::Data)>,
    ) -> Result<(), IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_edges(layer, edges)
    }

    /// Adds an edge in each direction for every `(a, b, data)` in `layer`, or none of
    /// them if any would fail: [`add_edge_bidi`](Self::add_edge_bidi) for many pairs.
    ///
    /// # Errors
    /// As [`add_edges`](Self::add_edges), for either direction of a pair.
    fn add_edges_bidi<N: Network>(
        &mut self,
        layer: N,
        edges: impl IntoIterator<Item = (EntityId<N::Entity>, EntityId<N::Entity>, N::Data)>,
    ) -> Result<(), IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_edges_bidi(layer, edges)
    }

    /// Add bidirectional edges corresponding to a simple graph `graph` among `entities` in
    /// `layer`. Each edge receives a copy of the same edge `data`.
    ///
    /// `SimpleGraph`s refer to vertices as integers from 0 to n-1, where n is the size of
    /// the graph (and the length of `entities`). Those integers map to the indices in
    /// `entities`: graph vertex `0` maps to `entities[0]`, etc.
    ///
    /// # Errors
    /// [`IxaError::InvalidEdgeData`] if `entities.len()` differs from the graph's size, or
    /// as [`add_edge_bidi`](Self::add_edge_bidi). Edges added before a failure are kept.
    ///
    /// # Example
    /// ```
    /// use ixa::network::generators::erdos_renyi_gnp;
    /// use ixa::prelude::*;
    ///
    /// define_entity!(Person);
    /// define_network!(Contact, Person);
    /// define_rng!(GraphRng);
    ///
    /// let mut context = Context::new();
    /// context.init_random(1);
    /// let people: Vec<_> = (0..100)
    ///     .map(|_| context.add_entity(with!(Person)).unwrap())
    ///     .collect();
    ///
    /// let graph = context.sample(GraphRng, |rng| erdos_renyi_gnp(people.len(), 0.05, rng).unwrap());
    /// context.add_simple_graph(Contact, &graph, &people, ()).unwrap();
    ///
    /// // Each undirected edge is stored once in each direction.
    /// assert_eq!(context.get_edge_count(Contact), 2 * graph.edges().len());
    /// ```
    fn add_simple_graph<N: Network>(
        &mut self,
        layer: N,
        graph: &generators::SimpleGraph,
        entities: &[EntityId<N::Entity>],
        data: N::Data,
    ) -> Result<(), IxaError> {
        if entities.len() != graph.n() {
            Err(IxaError::InvalidEdgeData {
                network: format!("{}::{layer:?}", N::name()),
                data: "mismatched simple graph size and entity list".into(),
            })
        } else {
            let edges = graph
                .edges()
                .iter()
                .map(|&(i, j)| (entities[i], entities[j], data.clone()));
            self.add_edges_bidi(layer, edges)?;
            Ok(())
        }
    }

    /// Removes and returns the edge in `layer` from `from` to `to`, or `None` if there is
    /// none. On an undirected network, removes both directions and returns the `from -> to`
    /// edge. The order of the remaining edges is not preserved.
    #[must_use = "returns None if there was no edge to remove"]
    fn remove_edge<N: Network>(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
    ) -> Option<Edge<N::Entity, N::Data>> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .remove_edge(layer, from, to)
    }

    /// Removes the edges in both directions between `a` and `b` and returns them as
    /// `(a -> b, b -> a)`, or removes nothing and returns `None` if either is missing.
    #[must_use = "returns None if the edges were not both present"]
    fn remove_edge_bidi<N: Network>(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
    ) -> Option<EdgePair<N>> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .remove_edge_bidi(layer, a, b)
    }

    /// Changes the data of the edge in `layer` from `from` to `to` in place, keeping its
    /// position among the edges of `from`. On an undirected network, updates both
    /// directions (running `update` once). Returns `Ok(false)`, without calling `update`,
    /// if there is no such edge. `update` runs on a clone of the data, which is stored only
    /// if it validates.
    ///
    /// # Errors
    /// [`IxaError::InvalidEdgeData`] if [`Network::validate`] rejects the updated data; the
    /// edge keeps its previous data.
    #[must_use = "returns Ok(false) if there is no such edge"]
    fn update_edge<N: Network>(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        update: impl FnOnce(&mut N::Data),
    ) -> Result<bool, IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .update_edge(layer, from, to, update)
    }

    /// Sets the data of the edge in `layer` from `from` to `to`, adding the edge if there
    /// is none. On an undirected network, adds or updates both directions. Returns the
    /// previous data, or `None` if the edge was added. An existing edge keeps its position
    /// among the edges of its endpoints.
    ///
    /// # Errors
    /// [`IxaError::CannotMakeEdgeToSelf`] if `from == to`; [`IxaError::InvalidEdgeData`] if
    /// [`Network::validate`] rejects `data`, leaving any existing edge as it was.
    fn add_or_update_edge<N: Network>(
        &mut self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<Option<N::Data>, IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_or_update_edge(layer, from, to, data)
    }

    /// [`update_edge`](Self::update_edge) for both directions between `a` and `b`:
    /// `update` runs once, on the data of `a -> b`, and the result is stored on both edges.
    /// Returns `Ok(false)`, without calling `update`, if either direction is missing.
    ///
    /// # Errors
    /// [`IxaError::InvalidEdgeData`] if [`Network::validate`] rejects the result; both
    /// edges keep their previous data.
    #[must_use = "returns Ok(false) if the edges are not both present"]
    fn update_edge_bidi<N: Network>(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        update: impl FnOnce(&mut N::Data),
    ) -> Result<bool, IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .update_edge_bidi(layer, a, b, update)
    }

    /// Sets the data of the edges in both directions between `a` and `b`, adding whichever
    /// is missing. Returns the previous data as `(a -> b, b -> a)`, `None` for a direction
    /// that was added.
    ///
    /// # Errors
    /// As [`add_or_update_edge`](Self::add_or_update_edge); nothing changes.
    fn add_or_update_edge_bidi<N: Network>(
        &mut self,
        layer: N,
        a: EntityId<N::Entity>,
        b: EntityId<N::Entity>,
        data: N::Data,
    ) -> Result<PreviousData<N>, IxaError> {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .add_or_update_edge_bidi(layer, a, b, data)
    }

    /// Removes every edge in `layer`.
    fn clear_layer<N: Network>(&mut self, layer: N) {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .layer_mut(layer)
            .clear();
    }

    /// A read-only view of `layer`: its edge count, every edge, and the per-entity reads
    /// without looking the layer up on each call.
    #[must_use]
    fn get_layer<N: Network>(&self, layer: N) -> LayerView<'_, N> {
        LayerView::new(self.get_data(NetworkPlugin::<N>::KEY).layer(layer))
    }

    /// The number of edges in `layer` (each direction in a directed network, each pair in
    /// an undirected network).
    #[must_use]
    fn get_edge_count<N: Network>(&self, layer: N) -> usize {
        self.get_layer(layer).edge_count()
    }

    /// The edge in `layer` from `from` to `to`, if any.
    #[must_use]
    fn get_edge<N: Network>(
        &self,
        layer: N,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
    ) -> Option<&Edge<N::Entity, N::Data>> {
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .get_edge(from, to)
    }

    /// The outgoing edges of `entity` in `layer`, in insertion order unless an edge was
    /// removed. Empty if it has none.
    #[must_use]
    fn get_edges<N: Network>(
        &self,
        layer: N,
        entity: EntityId<N::Entity>,
    ) -> &[Edge<N::Entity, N::Data>] {
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .get_edges(entity)
    }

    /// The number of outgoing edges of `entity` in `layer`.
    #[must_use]
    fn get_degree<N: Network>(&self, layer: N, entity: EntityId<N::Entity>) -> usize {
        self.get_edges(layer, entity).len()
    }

    /// Every entity with exactly `degree` outgoing edges in `layer`, in id order.
    #[must_use]
    fn find_entities_by_degree<N: Network>(
        &self,
        layer: N,
        degree: usize,
    ) -> Vec<EntityId<N::Entity>> {
        let population = self.get_entity_count::<N::Entity>();
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .find_entities_by_degree(degree, population)
    }

    /// Enables incremental degree-count indexing for `layer`, catching up from any
    /// existing edges. Idempotent if called more than once.
    ///
    /// Once enabled, [`mean_degree`](Self::mean_degree) runs in O(1) time and
    /// [`degree_distribution`](Self::degree_distribution) and
    /// [`degree_moment`](Self::degree_moment) run in O(max degree) time instead of
    /// scanning every entity.
    fn index_degree_counts<N: Network>(&mut self, layer: N) {
        self.get_data_mut(NetworkPlugin::<N>::KEY)
            .layer_mut(layer)
            .index_degree_counts();
    }

    /// The out-degree distribution of `layer` over entities with at least one outgoing
    /// edge: `result[d]` is the number of entities with `d` outgoing edges (`result[0]`
    /// is `0` when non-empty), so a non-empty result has `max degree + 1` entries and
    /// sums to the number of entities with outgoing edges. Returns an empty `Vec` when
    /// the layer has no edges.
    #[must_use]
    fn degree_distribution<N: Network>(&self, layer: N) -> Vec<usize> {
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .degree_distribution()
    }

    /// The mean out-degree (first raw moment) in `layer` of entities with at least one
    /// outgoing edge, or `0.0` when the layer has no edges. Entities without outgoing
    /// edges are left out.
    #[must_use]
    fn mean_degree<N: Network>(&self, layer: N) -> f64 {
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .mean_degree()
    }

    /// The `order`-th raw moment of the out-degree distribution in `layer` over entities
    /// with at least one outgoing edge: the mean of `degree^order` across those entities,
    /// or `0.0` when the layer has no edges. Entities without outgoing edges are left out.
    #[must_use]
    fn degree_moment<N: Network>(&self, layer: N, order: u32) -> f64 {
        self.get_data(NetworkPlugin::<N>::KEY)
            .layer(layer)
            .degree_moment(order)
    }

    /// A uniformly random outgoing edge of `entity` in `layer`, or `None` if it has none.
    #[must_use]
    fn sample_edge<N: Network, R: RngId + 'static>(
        &self,
        rng_id: R,
        layer: N,
        entity: EntityId<N::Entity>,
    ) -> Option<&Edge<N::Entity, N::Data>>
    where
        R::RngType: Rng,
    {
        let edges = self.get_edges(layer, entity);
        if edges.is_empty() {
            return None;
        }
        let index = self.sample_range(rng_id, 0..edges.len());
        Some(&edges[index])
    }

    /// An outgoing edge of `entity` in `layer` drawn with probability proportional to
    /// `weight(edge)`, or `None` if it has no edges or no edge has a positive weight (no
    /// random number is drawn then). `weight` is called twice per edge and must return the
    /// same value both times (no randomness or mutable state), and nothing is allocated;
    /// store a weight in the edge data if it is expensive to compute.
    ///
    /// # Panics
    /// If a weight is negative or not finite, or the weights overflow when summed.
    #[must_use]
    fn sample_edge_weighted<N: Network, R: RngId + 'static>(
        &self,
        rng_id: R,
        layer: N,
        entity: EntityId<N::Entity>,
        weight: impl Fn(&Edge<N::Entity, N::Data>) -> f64,
    ) -> Option<&Edge<N::Entity, N::Data>>
    where
        R::RngType: Rng,
    {
        let edges = self.get_edges(layer, entity);
        if edges.is_empty() {
            return None;
        }
        let mut total = 0.0;
        for edge in edges {
            let edge_weight = weight(edge);
            assert!(
                edge_weight >= 0.0 && edge_weight.is_finite(),
                "edge weights must be nonnegative finite numbers (edge to {:?})",
                edge.neighbor
            );
            total += edge_weight;
        }
        assert!(
            total.is_finite(),
            "edge weights must not overflow when summed"
        );
        if total == 0.0 {
            return None;
        }

        let draw: f64 = self.sample_range(rng_id, 0.0..total);
        let mut running_total = 0.0;
        let mut last_positive = None;
        for edge in edges {
            let edge_weight = weight(edge);
            if edge_weight > 0.0 {
                last_positive = Some(edge);
                running_total += edge_weight;
                if draw < running_total {
                    return Some(edge);
                }
            }
        }
        // Rounding can leave `draw` past the running sum; the last positive edge is the
        // one it belongs to.
        last_positive
    }
}

impl ContextNetworkExt for Context {}

#[cfg(test)]
// Tests for the inner core.
mod test_inner {
    use super::NetworkStorage;
    use crate::error::IxaError;
    use crate::network::edge::Edge;
    use crate::{define_entity, define_network};

    define_entity!(Person);

    define_network!(Weighted, Person, data = f32);
    define_network!(Flagged, Person, data = bool);
    define_network!(Layered, Person, layers = { Home, School }, data = f32);

    #[test]
    fn add_edge_with_data() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Flagged, PersonId::new(1), PersonId::new(2), true)
            .unwrap();
        let edge = nd
            .layer(Flagged)
            .get_edge(PersonId::new(1), PersonId::new(2))
            .unwrap();
        assert!(edge.data);
    }

    #[test]
    fn add_two_edges() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.01)
            .unwrap();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(3), 0.02)
            .unwrap();
        assert_eq!(
            nd.layer(Weighted).get_edges(PersonId::new(1)),
            &[
                Edge {
                    neighbor: PersonId::new(2),
                    data: 0.01
                },
                Edge {
                    neighbor: PersonId::new(3),
                    data: 0.02
                }
            ]
        );
    }

    #[test]
    fn layers_are_independent() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Layered::Home, PersonId::new(1), PersonId::new(2), 0.01)
            .unwrap();
        nd.add_edge(Layered::School, PersonId::new(1), PersonId::new(2), 0.02)
            .unwrap();
        assert_eq!(
            nd.layer(Layered::Home)
                .get_edge(PersonId::new(1), PersonId::new(2))
                .unwrap()
                .data,
            0.01
        );
        assert_eq!(
            nd.layer(Layered::School)
                .get_edge(PersonId::new(1), PersonId::new(2))
                .unwrap()
                .data,
            0.02
        );
        assert_eq!(nd.layer(Layered::Home).get_edges(PersonId::new(1)).len(), 1);

        nd.layer_mut(Layered::School).clear();
        assert!(nd
            .layer(Layered::School)
            .get_edges(PersonId::new(1))
            .is_empty());
        assert_eq!(nd.layer(Layered::Home).get_edges(PersonId::new(1)).len(), 1);
    }

    #[test]
    fn clear_keeps_degree_zero_reporting() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Layered::School, PersonId::new(1), PersonId::new(2), 1.0)
            .unwrap();
        nd.layer_mut(Layered::School).clear();
        assert_eq!(
            nd.layer(Layered::School).find_entities_by_degree(0, 3),
            vec![PersonId::new(0), PersonId::new(1), PersonId::new(2)]
        );
    }

    #[test]
    fn add_edge_twice_fails() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.01)
            .unwrap();
        assert!(matches!(
            nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.02),
            Err(IxaError::EdgeAlreadyExists)
        ));
    }

    #[test]
    fn add_remove_add_edge() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.01)
            .unwrap();
        let removed = nd
            .layer_mut(Weighted)
            .remove_edge(PersonId::new(1), PersonId::new(2))
            .unwrap();
        assert_eq!(removed.data, 0.01);
        assert!(nd
            .layer(Weighted)
            .get_edge(PersonId::new(1), PersonId::new(2))
            .is_none());
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.02)
            .unwrap();
        assert_eq!(
            nd.layer(Weighted)
                .get_edge(PersonId::new(1), PersonId::new(2))
                .unwrap()
                .data,
            0.02
        );
    }

    #[test]
    fn remove_nonexistent_edge() {
        let mut nd = NetworkStorage::new();
        assert!(nd
            .layer_mut(Weighted)
            .remove_edge(PersonId::new(1), PersonId::new(2))
            .is_none());
    }

    #[test]
    fn add_edge_to_self() {
        let mut nd = NetworkStorage::new();
        assert!(matches!(
            nd.add_edge(Weighted, PersonId::new(1), PersonId::new(1), 0.01),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
    }

    #[test]
    fn find_people_by_degree() {
        let mut nd = NetworkStorage::new();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(2), 0.0)
            .unwrap();
        nd.add_edge(Weighted, PersonId::new(1), PersonId::new(3), 0.0)
            .unwrap();
        nd.add_edge(Weighted, PersonId::new(2), PersonId::new(3), 0.0)
            .unwrap();
        nd.add_edge(Weighted, PersonId::new(3), PersonId::new(2), 0.0)
            .unwrap();
        assert_eq!(
            nd.layer(Weighted).find_entities_by_degree(2, 4),
            vec![PersonId::new(1)]
        );
        assert_eq!(
            nd.layer(Weighted).find_entities_by_degree(1, 4),
            vec![PersonId::new(2), PersonId::new(3)]
        );
        assert_eq!(
            nd.layer(Weighted).find_entities_by_degree(0, 4),
            vec![PersonId::new(0)]
        );
    }
}

#[cfg(test)]
// Tests for the API.
mod test_api {
    use crate::context::Context;
    use crate::network::generators::SimpleGraph;
    use crate::network::test_api::Contact::Household;
    use crate::network::{ContextNetworkExt, Network};
    use crate::prelude::*;
    use crate::random::ContextRandomExt;
    use crate::{define_entity, define_network, define_property, define_rng, with};

    define_entity!(Person);
    define_property!(struct Age(u8), Person);

    define_network!(Contact, Person, layers = { Household, School }, data = f64);
    define_network!(Tagged, Person, data = u32);
    define_rng!(NetworkTestRng);

    fn setup() -> (Context, PersonId, PersonId) {
        let mut context = Context::new();
        let person1 = context.add_entity(with!(Person, Age(1))).unwrap();
        let person2 = context.add_entity(with!(Person, Age(2))).unwrap();
        (context, person1, person2)
    }

    #[test]
    fn layer_metadata() {
        assert_eq!(Contact::ALL, &[Contact::Household, Contact::School]);
        assert_eq!(Contact::School.layer(), 1);
        assert_eq!(Tagged::ALL, &[Tagged]);
        assert_eq!(Tagged.layer(), 0);
        assert_eq!(<Contact as Network>::name(), "Contact");
    }

    #[test]
    fn networks_are_independent() {
        let (mut context, person1, person2) = setup();
        context
            .add_edge(Contact::School, person1, person2, 0.5)
            .unwrap();
        context.add_edge(Tagged, person1, person2, 7).unwrap();
        assert_eq!(context.get_degree(Contact::School, person1), 1);
        assert_eq!(context.get_edge(Tagged, person1, person2).unwrap().data, 7);

        context.clear_layer(Contact::School);
        assert_eq!(context.get_degree(Contact::School, person1), 0);
        assert_eq!(context.get_degree(Tagged, person1), 1);
    }

    #[test]
    fn add_edges_bulk() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context
            .add_edges(
                Contact::School,
                [(person1, person2, 1.0), (person1, person3, 2.0)],
            )
            .unwrap();
        assert_eq!(context.get_degree(Contact::School, person1), 2);
        assert_eq!(context.get_degree(Contact::Household, person1), 0);

        // A duplicate fails the whole batch, including the edge before it.
        let result = context.add_edges(
            Contact::School,
            [(person2, person1, 1.0), (person1, person2, 1.0)],
        );
        assert!(matches!(result, Err(IxaError::EdgeAlreadyExists)));
        assert_eq!(context.get_degree(Contact::School, person2), 0);
        assert_eq!(context.get_degree(Contact::School, person1), 2);
    }

    #[test]
    fn add_edges_is_all_or_nothing() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();

        let self_loop = [(person1, person2, 1.0), (person3, person3, 1.0)];
        assert!(matches!(
            context.add_edges(Contact::School, self_loop),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
        let invalid_data = [(person1, person2, 1.0), (person1, person3, -1.0)];
        assert!(matches!(
            context.add_edges(Contact::School, invalid_data),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        let repeated_in_batch = [
            (person1, person2, 1.0),
            (person2, person3, 1.0),
            (person1, person2, 2.0),
        ];
        assert!(matches!(
            context.add_edges(Contact::School, repeated_in_batch),
            Err(IxaError::EdgeAlreadyExists)
        ));
        for person in [person1, person2, person3] {
            assert_eq!(context.get_degree(Contact::School, person), 0);
        }
    }

    #[test]
    fn add_edges_removes_its_edges_when_the_iterator_panics() {
        use std::panic::{catch_unwind, AssertUnwindSafe};

        let (mut context, person1, person2) = setup();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let edges = std::iter::once((person1, person2, 1.0)).chain(std::iter::once_with(
                || -> (PersonId, PersonId, f64) { panic!("no more edges") },
            ));
            let _ = context.add_edges(Contact::School, edges);
        }));
        assert!(result.is_err());
        assert_eq!(context.get_degree(Contact::School, person1), 0);
    }

    #[test]
    fn add_edges_bidi() {
        // Large enough that every list outgrows the per-edge duplicate check.
        let size = 80;
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..size)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        let mut pairs = Vec::new();
        for (index, &a) in people.iter().enumerate() {
            for &b in &people[index + 1..] {
                pairs.push((a, b, 0.5));
            }
        }
        context
            .add_edges_bidi(Contact::School, pairs.iter().copied())
            .unwrap();
        for &person in &people {
            assert_eq!(context.get_degree(Contact::School, person), size - 1);
        }
        let last = people[size - 1];
        assert!(context.get_edge(Contact::School, last, people[0]).is_some());

        // Each of these fails after a valid pair, which is not kept.
        let reversed_pair = [(people[0], people[1], 0.5), (people[1], people[0], 0.5)];
        assert!(matches!(
            context.add_edges_bidi(Contact::Household, reversed_pair),
            Err(IxaError::EdgeAlreadyExists)
        ));
        let self_loop = [(people[0], people[1], 0.5), (people[2], people[2], 0.5)];
        assert!(matches!(
            context.add_edges_bidi(Contact::Household, self_loop),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
        let invalid_data = [
            (people[0], people[1], 0.5),
            (people[2], people[3], f64::NAN),
        ];
        assert!(matches!(
            context.add_edges_bidi(Contact::Household, invalid_data),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert!(context.degree_distribution(Contact::Household).is_empty());
    }

    #[test]
    fn add_edge_bidi() {
        let (mut context, person1, person2) = setup();
        context
            .add_edge_bidi(Contact::Household, person1, person2, 0.5)
            .unwrap();
        assert_eq!(
            context
                .get_edge(Contact::Household, person1, person2)
                .unwrap()
                .data,
            0.5
        );
        assert_eq!(
            context
                .get_edge(Contact::Household, person2, person1)
                .unwrap()
                .data,
            0.5
        );

        // Either direction existing fails the whole call and inserts nothing.
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context
            .add_edge(Contact::Household, person3, person1, 1.0)
            .unwrap();
        assert!(matches!(
            context.add_edge_bidi(Contact::Household, person1, person3, 1.0),
            Err(IxaError::EdgeAlreadyExists)
        ));
        assert!(context
            .get_edge(Contact::Household, person1, person3)
            .is_none());
        assert!(matches!(
            context.add_edge_bidi(Contact::Household, person1, person1, 1.0),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
    }

    // Hand-written impls can disagree with `ALL`; the macro cannot (a repeated layer is a
    // compile error), so these are written out.
    mod hand_written {
        use std::sync::atomic::AtomicUsize;

        use super::Person;
        use crate::network::{initialize_network_id, Network};

        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub enum Misordered {
            A,
            B,
        }

        impl Network for Misordered {
            type Entity = Person;
            type Data = ();
            const ALL: &'static [Self] = &[Misordered::A, Misordered::B];
            fn layer(self) -> usize {
                match self {
                    Misordered::A => 1,
                    Misordered::B => 0,
                }
            }
            fn id() -> usize {
                static INDEX: AtomicUsize = AtomicUsize::new(usize::MAX);
                initialize_network_id::<Self>(&INDEX)
            }
        }

        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub enum OutOfRange {
            A,
            B,
        }

        impl Network for OutOfRange {
            type Entity = Person;
            type Data = ();
            const ALL: &'static [Self] = &[OutOfRange::A];
            fn layer(self) -> usize {
                match self {
                    OutOfRange::A => 0,
                    OutOfRange::B => 1,
                }
            }
            fn id() -> usize {
                static INDEX: AtomicUsize = AtomicUsize::new(usize::MAX);
                initialize_network_id::<Self>(&INDEX)
            }
        }
    }
    use hand_written::{Misordered, OutOfRange};

    #[test]
    #[should_panic(expected = "every layer must appear once in ALL")]
    fn misordered_layer_panics() {
        crate::network::register_network::<Misordered>();
        let (mut context, person1, person2) = setup();
        let _ = context.add_edge(Misordered::B, person1, person2, ());
    }

    #[test]
    #[should_panic(expected = "network OutOfRange: layer B has index 1 but ALL has 1 layers")]
    fn layer_outside_all_panics() {
        crate::network::register_network::<OutOfRange>();
        let (mut context, person1, person2) = setup();
        let _ = context.add_edge(OutOfRange::B, person1, person2, ());
    }

    define_network!(
        Shared,
        Person,
        data = f64,
        validate = |rate: &f64| (0.0..=1.0).contains(rate)
    );
    define_network!(Weighted32, Person, data = f32);

    #[test]
    fn float_data_is_validated_by_default() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        for bad in [f64::NAN, -1.0, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                context.add_edge(Contact::Household, person1, person2, bad),
                Err(IxaError::InvalidEdgeData { .. })
            ));
            assert!(matches!(
                context.add_edge_bidi(Contact::Household, person1, person2, bad),
                Err(IxaError::InvalidEdgeData { .. })
            ));
            assert!(matches!(
                context.add_edges(Contact::Household, [(person1, person2, bad)]),
                Err(IxaError::InvalidEdgeData { .. })
            ));
        }
        assert_eq!(context.get_degree(Contact::Household, person1), 0);
        assert_eq!(context.get_degree(Contact::Household, person2), 0);
        assert!(matches!(
            context.add_edge(Weighted32, person1, person2, f32::NAN),
            Err(IxaError::InvalidEdgeData { .. })
        ));

        // Zero and any finite non-negative value are fine, as is non-float data.
        context
            .add_edge(Contact::Household, person1, person2, 0.0)
            .unwrap();
        context
            .add_edge(Contact::Household, person1, person3, f64::MAX)
            .unwrap();
        context
            .add_edge(Tagged, person1, person2, u32::MAX)
            .unwrap();

        let error = context
            .add_edge(Contact::Household, person2, person1, -0.5)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid edge data -0.5 in network Contact"
        );
    }

    #[test]
    fn custom_validate_replaces_the_default() {
        let (mut context, person1, person2) = setup();
        assert!(matches!(
            context.add_edge(Shared, person1, person2, 1.5),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        context.add_edge(Shared, person1, person2, 1.0).unwrap();

        // A rejected update leaves the edge as it was.
        assert!(matches!(
            context.update_edge(Shared, person1, person2, |rate| *rate += 1.0),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(
            context.get_edge(Shared, person1, person2).unwrap().data,
            1.0
        );
        assert!(context
            .update_edge(Shared, person1, person2, |rate| *rate -= 0.5)
            .unwrap());
        assert_eq!(
            context.get_edge(Shared, person1, person2).unwrap().data,
            0.5
        );
    }

    #[test]
    fn degree_distribution_of_empty_population() {
        let context = Context::new();
        assert!(context.degree_distribution(Contact::School).is_empty());
        assert!(context
            .get_layer(Contact::School)
            .degree_distribution()
            .is_empty());
    }

    #[test]
    fn remove_edge_bidi() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context
            .add_edge_bidi(Contact::Household, person1, person2, 0.5)
            .unwrap();
        context
            .add_edge_bidi(Contact::School, person1, person2, 0.25)
            .unwrap();

        let (forward, backward) = context
            .remove_edge_bidi(Contact::Household, person1, person2)
            .unwrap();
        assert_eq!((forward.neighbor, forward.data), (person2, 0.5));
        assert_eq!((backward.neighbor, backward.data), (person1, 0.5));
        assert_eq!(context.get_degree(Contact::Household, person1), 0);
        assert_eq!(context.get_degree(Contact::Household, person2), 0);
        assert_eq!(context.get_degree(Contact::School, person1), 1);

        // Only one direction present: nothing is removed.
        context
            .add_edge(Contact::Household, person1, person3, 1.0)
            .unwrap();
        assert!(context
            .remove_edge_bidi(Contact::Household, person1, person3)
            .is_none());
        assert!(context
            .remove_edge_bidi(Contact::Household, person3, person1)
            .is_none());
        assert!(context
            .get_edge(Contact::Household, person1, person3)
            .is_some());
    }

    #[test]
    fn add_or_update_edge() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();

        assert_eq!(
            context
                .add_or_update_edge(Shared, person1, person2, 0.25)
                .unwrap(),
            None
        );
        context.add_edge(Shared, person1, person3, 0.5).unwrap();

        // Updating returns the previous data and keeps the edge's position.
        assert_eq!(
            context
                .add_or_update_edge(Shared, person1, person2, 0.75)
                .unwrap(),
            Some(0.25)
        );
        let edges: Vec<_> = context
            .get_edges(Shared, person1)
            .iter()
            .map(|edge| (edge.neighbor, edge.data))
            .collect();
        assert_eq!(edges, vec![(person2, 0.75), (person3, 0.5)]);
        assert_eq!(context.get_degree(Shared, person2), 0);

        // Rejected data changes nothing, whether or not the edge exists.
        assert!(matches!(
            context.add_or_update_edge(Shared, person1, person2, 1.5),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(
            context.get_edge(Shared, person1, person2).unwrap().data,
            0.75
        );
        assert!(matches!(
            context.add_or_update_edge(Shared, person2, person1, 1.5),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert!(context.get_edge(Shared, person2, person1).is_none());
        assert!(matches!(
            context.add_or_update_edge(Shared, person1, person1, 0.5),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
    }

    #[test]
    fn update_edge_in_place() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.add_edge(Tagged, person1, person2, 1).unwrap();
        context.add_edge(Tagged, person1, person3, 2).unwrap();

        assert!(context
            .update_edge(Tagged, person1, person2, |data| *data += 10)
            .unwrap());
        let edges: Vec<_> = context
            .get_edges(Tagged, person1)
            .iter()
            .map(|e| (e.neighbor, e.data))
            .collect();
        assert_eq!(edges, vec![(person2, 11), (person3, 2)]);

        let mut called = false;
        assert!(!context
            .update_edge(Tagged, person2, person1, |_| called = true)
            .unwrap());
        assert!(!called);
        assert!(context.get_edge(Tagged, person2, person1).is_none());
    }

    #[test]
    fn add_simple_graph() {
        let mut ctx = Context::new();
        let layer = Contact::Household;
        let n = 4;
        let people: Vec<PersonId> = (0..n)
            .map(|_| ctx.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        let graph = SimpleGraph::new(n, vec![(0, 1), (0, 2)]).unwrap();

        let data = 0.0;
        ctx.add_simple_graph(layer, &graph, &people, data).unwrap();
        assert_eq!(ctx.get_edge_count::<Contact>(Household), n);
        assert_eq!(ctx.get_degree::<Contact>(Household, people[0]), 2);
        assert_eq!(ctx.get_degree::<Contact>(Household, people[1]), 1);
        assert_eq!(ctx.get_degree::<Contact>(Household, people[2]), 1);
        assert_eq!(ctx.get_degree::<Contact>(Household, people[3]), 0);
    }

    #[test]
    #[should_panic(expected = "must not overflow")]
    fn sample_edge_weighted_overflow_panics() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.init_random(42);
        context
            .add_edge(Contact::Household, person1, person2, f64::MAX)
            .unwrap();
        context
            .add_edge(Contact::Household, person1, person3, f64::MAX)
            .unwrap();
        let _ =
            context.sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |e| e.data);
    }

    #[test]
    fn find_isolates_over_population() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context
            .add_edge(Contact::School, person1, person2, 1.0)
            .unwrap();
        assert_eq!(
            context.find_entities_by_degree(Contact::School, 0),
            vec![person2, person3]
        );
        assert_eq!(
            context.find_entities_by_degree(Contact::Household, 0),
            vec![person1, person2, person3]
        );
    }

    #[test]
    fn degree_distribution() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        assert!(context.degree_distribution(Contact::School).is_empty());

        context
            .add_edge(Contact::School, person1, person2, 1.0)
            .unwrap();
        context
            .add_edge(Contact::School, person1, person3, 1.0)
            .unwrap();
        context
            .add_edge(Contact::School, person2, person3, 1.0)
            .unwrap();
        assert_eq!(context.degree_distribution(Contact::School), vec![0, 1, 1]);
        assert_eq!(
            context.get_layer(Contact::School).degree_distribution(),
            vec![0, 1, 1]
        );
        assert!(context.degree_distribution(Contact::Household).is_empty());
    }

    #[test]
    fn edge_count_follows_every_change() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let school = Contact::School;
        assert_eq!(context.get_edge_count(school), 0);

        context.add_edge(school, person1, person2, 1.0).unwrap();
        context
            .add_edge_bidi(school, person2, person3, 1.0)
            .unwrap();
        assert_eq!(context.get_edge_count(school), 3);

        // Rejected changes and changes to an edge's data leave the count alone.
        assert!(context.add_edge(school, person1, person2, 1.0).is_err());
        assert!(context
            .add_edge_bidi(school, person3, person2, 1.0)
            .is_err());
        let rejected_batch = [(person3, person1, 1.0), (person1, person2, 1.0)];
        assert!(context.add_edges(school, rejected_batch).is_err());
        assert!(context
            .update_edge(school, person1, person2, |rate| *rate = 0.5)
            .unwrap());
        let previous = context.add_or_update_edge(school, person1, person2, 0.25);
        assert_eq!(previous.unwrap(), Some(0.5));
        assert_eq!(context.get_edge_count(school), 3);

        assert_eq!(
            context
                .add_or_update_edge(school, person3, person1, 1.0)
                .unwrap(),
            None
        );
        context
            .add_edges(school, [(person1, person3, 1.0)])
            .unwrap();
        assert_eq!(context.get_edge_count(school), 5);

        assert!(context.remove_edge(school, person1, person2).is_some());
        assert!(context.remove_edge(school, person1, person2).is_none());
        assert!(context.remove_edge_bidi(school, person2, person3).is_some());
        assert_eq!(context.get_edge_count(school), 2);
        assert_eq!(context.get_edge_count(Contact::Household), 0);

        context.clear_layer(school);
        assert_eq!(context.get_edge_count(school), 0);
    }

    #[test]
    fn update_edge_bidi() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let school = Contact::School;
        context
            .add_edge_bidi(school, person1, person2, 0.5)
            .unwrap();
        context.add_edge(school, person1, person3, 0.5).unwrap();
        let data = |context: &Context, from, to| context.get_edge(school, from, to).unwrap().data;

        let mut calls = 0;
        let updated = context.update_edge_bidi(school, person2, person1, |rate| {
            calls += 1;
            *rate *= 0.5;
        });
        assert!(updated.unwrap());
        assert_eq!(calls, 1);
        assert_eq!(data(&context, person1, person2), 0.25);
        assert_eq!(data(&context, person2, person1), 0.25);

        // When the directions differ, the result for `a -> b` goes on both.
        assert!(context
            .update_edge(school, person1, person2, |rate| *rate = 1.0)
            .unwrap());
        assert!(context
            .update_edge_bidi(school, person1, person2, |rate| *rate += 1.0)
            .unwrap());
        assert_eq!(data(&context, person1, person2), 2.0);
        assert_eq!(data(&context, person2, person1), 2.0);

        // A rejected value changes neither.
        let result = context.update_edge_bidi(school, person1, person2, |rate| *rate -= 2.5);
        assert!(matches!(result, Err(IxaError::InvalidEdgeData { .. })));
        assert_eq!(data(&context, person1, person2), 2.0);
        assert_eq!(data(&context, person2, person1), 2.0);

        // Without both directions nothing is called or changed.
        let one_way = context.update_edge_bidi(school, person1, person3, |_| panic!("called"));
        assert!(!one_way.unwrap());
        let unconnected = context.update_edge_bidi(school, person2, person3, |_| panic!("called"));
        assert!(!unconnected.unwrap());
        assert_eq!(data(&context, person1, person3), 0.5);
    }

    #[test]
    fn add_or_update_edge_bidi() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let school = Contact::School;
        let data = |context: &Context, from, to| context.get_edge(school, from, to).unwrap().data;

        let added = context.add_or_update_edge_bidi(school, person1, person2, 0.5);
        assert_eq!(added.unwrap(), (None, None));
        let replaced = context.add_or_update_edge_bidi(school, person2, person1, 0.75);
        assert_eq!(replaced.unwrap(), (Some(0.5), Some(0.5)));
        assert_eq!(context.get_edge_count(school), 2);

        // A one-way edge gets its other direction, and both get the new data.
        context.add_edge(school, person1, person3, 0.1).unwrap();
        let completed = context.add_or_update_edge_bidi(school, person3, person1, 0.2);
        assert_eq!(completed.unwrap(), (None, Some(0.1)));
        assert_eq!(data(&context, person1, person3), 0.2);
        assert_eq!(data(&context, person3, person1), 0.2);
        assert_eq!(context.get_edge_count(school), 4);

        assert!(matches!(
            context.add_or_update_edge_bidi(school, person1, person1, 0.5),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
        assert!(matches!(
            context.add_or_update_edge_bidi(school, person1, person2, -1.0),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert!(matches!(
            context.add_or_update_edge_bidi(school, person2, person3, f64::NAN),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(data(&context, person1, person2), 0.75);
        assert_eq!(context.get_edge_count(school), 4);
    }

    #[test]
    fn clear_layer_then_redraw() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        for day in 0..3 {
            context.clear_layer(Contact::School);
            assert_eq!(context.get_edge_count(Contact::School), 0);
            assert!(context.degree_distribution(Contact::School).is_empty());
            let (a, b) = [(person1, person2), (person2, person3), (person3, person1)][day];
            context.add_edge_bidi(Contact::School, a, b, 1.0).unwrap();
            context
                .add_edge_bidi(Contact::Household, a, b, 1.0)
                .unwrap();
            assert_eq!(context.get_edge_count(Contact::School), 2);
        }
        // Clearing one layer leaves the other alone.
        assert_eq!(context.get_edge_count(Contact::Household), 6);
    }

    #[test]
    fn layer_view() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let person4 = context.add_entity(with!(Person, Age(4))).unwrap();
        context
            .add_edges_bidi(
                Contact::School,
                [(person3, person1, 0.5), (person1, person2, 0.25)],
            )
            .unwrap();
        context
            .add_edge(Contact::School, person2, person3, 1.0)
            .unwrap();

        let layer = context.get_layer(Contact::School);
        assert_eq!(layer.edge_count(), 5);
        assert_eq!(layer.get_degree(person1), 2);
        assert_eq!(layer.get_degree(person4), 0);
        assert_eq!(
            layer.get_edges(person1),
            context.get_edges(Contact::School, person1)
        );
        assert_eq!(layer.get_edge(person2, person3).unwrap().data, 1.0);
        assert!(layer.get_edge(person3, person2).is_none());

        // Every edge, by source id and then in the order it was added.
        let edges: Vec<(PersonId, PersonId, f64)> = layer
            .iter()
            .map(|(source, edge)| (source, edge.neighbor, edge.data))
            .collect();
        assert_eq!(
            edges,
            vec![
                (person1, person3, 0.5),
                (person1, person2, 0.25),
                (person2, person1, 0.25),
                (person2, person3, 1.0),
                (person3, person1, 0.5),
            ]
        );

        // One direction of each pair: the edges from a lower id to a higher one.
        let pairs: Vec<(PersonId, PersonId)> = layer
            .iter_bidi()
            .map(|(source, edge)| (source, edge.neighbor))
            .collect();
        assert_eq!(
            pairs,
            vec![(person1, person3), (person1, person2), (person2, person3)]
        );

        assert_eq!(context.get_layer(Contact::Household).edge_count(), 0);
        assert_eq!(context.get_layer(Contact::Household).iter().count(), 0);
    }

    #[test]
    fn degree_distribution_excludes_entities_without_edges() {
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..10)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        // Only people in the middle of the id range have edges.
        context
            .add_edges_bidi(
                Contact::School,
                [(people[3], people[4], 1.0), (people[4], people[6], 1.0)],
            )
            .unwrap();
        assert_eq!(context.degree_distribution(Contact::School), vec![0, 2, 1]);
        assert!(context
            .remove_edge_bidi(Contact::School, people[4], people[6])
            .is_some());
        assert_eq!(context.degree_distribution(Contact::School), vec![0, 2]);
        assert!(context
            .remove_edge_bidi(Contact::School, people[3], people[4])
            .is_some());
        assert!(context.degree_distribution(Contact::School).is_empty());
    }

    #[test]
    fn mean_degree_is_over_entities_with_an_edge() {
        let mut context = Context::new();
        assert_eq!(context.mean_degree(Contact::School), 0.0);

        let people: Vec<PersonId> = (0..10)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        assert_eq!(context.mean_degree(Contact::School), 0.0);

        // Person 4 has two neighbors, persons 3 and 6 one each; the other seven have none.
        context
            .add_edges_bidi(
                Contact::School,
                [(people[3], people[4], 1.0), (people[4], people[6], 1.0)],
            )
            .unwrap();
        assert_eq!(context.mean_degree(Contact::School), 4.0 / 3.0);
        assert_eq!(context.get_layer(Contact::School).mean_degree(), 4.0 / 3.0);
        assert_eq!(context.degree_moment(Contact::School, 1), 4.0 / 3.0);
        assert_eq!(context.mean_degree(Contact::Household), 0.0);

        // Matches the degree distribution directly.
        let distribution = context.degree_distribution(Contact::School);
        let mut degree_sum = 0;
        let mut connected = 0;
        for (degree, &count) in distribution.iter().enumerate() {
            degree_sum += degree * count;
            connected += count;
        }
        assert_eq!(
            context.mean_degree(Contact::School),
            degree_sum as f64 / connected as f64
        );

        // A one-way edge counts for its source only.
        context
            .add_edge(Contact::School, people[9], people[0], 1.0)
            .unwrap();
        assert_eq!(context.mean_degree(Contact::School), 5.0 / 4.0);

        // People added later have no edges, so the mean does not move.
        for _ in 0..5 {
            context.add_entity(with!(Person, Age(0))).unwrap();
        }
        assert_eq!(context.mean_degree(Contact::School), 5.0 / 4.0);

        // Removing edges drops entities with no remaining outgoing edges.
        assert!(context
            .remove_edge_bidi(Contact::School, people[4], people[6])
            .is_some());
        assert_eq!(context.mean_degree(Contact::School), 1.0);

        context.clear_layer(Contact::School);
        assert_eq!(context.mean_degree(Contact::School), 0.0);
    }

    #[test]
    fn degree_moment_raw_moments_and_edge_cases() {
        let mut context = Context::new();
        for order in [0, 1, 2, 3, 4, 5, u32::MAX] {
            assert_eq!(context.degree_moment(Contact::School, order), 0.0);
            assert_eq!(context.get_layer(Contact::School).degree_moment(order), 0.0);
        }

        let people: Vec<PersonId> = (0..7)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        // Out-degrees: p0 = 1, p1 = 2, p2 = 3; p3..p6 have out-degree 0 (some have incoming).
        context
            .add_edges(
                Contact::School,
                [
                    (people[0], people[3], 1.0),
                    (people[1], people[3], 1.0),
                    (people[1], people[4], 1.0),
                    (people[2], people[3], 1.0),
                    (people[2], people[4], 1.0),
                    (people[2], people[5], 1.0),
                ],
            )
            .unwrap();

        let expected = [
            (0, 1.0),
            (1, 2.0),
            (2, 14.0 / 3.0),
            (3, 12.0),
            (4, 98.0 / 3.0),
            (5, 92.0),
        ];
        let layer = context.get_layer(Contact::School);
        for (order, expected_value) in expected {
            assert_eq!(
                context.degree_moment(Contact::School, order),
                expected_value
            );
            assert_eq!(layer.degree_moment(order), expected_value);
        }

        // Matches computing each moment from degree_distribution.
        let distribution = context.degree_distribution(Contact::School);
        let connected: usize = distribution.iter().sum();
        for order in 0..=5 {
            let from_dist: f64 = distribution
                .iter()
                .enumerate()
                .skip(1)
                .map(|(degree, &count)| count as f64 * (degree as f64).powi(order as i32))
                .sum::<f64>()
                / connected as f64;
            assert!((context.degree_moment(Contact::School, order) - from_dist).abs() < 1e-12);
        }

        // Very large order overflows to infinity for degree >= 2 and stays 1.0 for degree 1.
        assert_eq!(
            context.degree_moment(Contact::School, u32::MAX),
            f64::INFINITY
        );
        context
            .add_edge(Contact::Household, people[0], people[1], 1.0)
            .unwrap();
        assert_eq!(context.degree_moment(Contact::Household, u32::MAX), 1.0);
    }

    #[test]
    fn degree_moments_on_undirected_network() {
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..6)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();

        // Star graph: center p0 has degree 3, leaves p1..p3 have degree 1, p4..p5 isolated.
        context
            .add_edges(
                Partnership::Main,
                [
                    (people[0], people[1], ()),
                    (people[0], people[2], ()),
                    (people[0], people[3], ()),
                ],
            )
            .unwrap();

        let layer = context.get_layer(Partnership::Main);
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 3, 0, 1]
        );
        assert_eq!(layer.degree_distribution(), vec![0, 3, 0, 1]);
        assert_eq!(context.mean_degree(Partnership::Main), 1.5);
        assert_eq!(layer.mean_degree(), 1.5);
        assert_eq!(context.degree_moment(Partnership::Main, 0), 1.0);
        assert_eq!(context.degree_moment(Partnership::Main, 1), 1.5);
        assert_eq!(context.degree_moment(Partnership::Main, 2), 3.0);
        assert_eq!(context.degree_moment(Partnership::Main, 3), 7.5);
        assert_eq!(layer.degree_moment(2), 3.0);
        assert_eq!(layer.degree_moment(3), 7.5);

        // Indexed star has a zero-count gap at degree 2; huge order must return infinity,
        // not NaN from `0.0 * inf`.
        context.index_degree_counts(Partnership::Main);
        assert_eq!(
            context.degree_moment(Partnership::Main, u32::MAX),
            f64::INFINITY
        );
    }

    #[test]
    fn index_degree_counts_catches_up_and_stays_in_sync() {
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..6)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();

        // Enable indexing on Main before adding edges, and on Casual after adding edges.
        context.index_degree_counts(Partnership::Main);
        context.index_degree_counts(Partnership::Main);
        assert!(context.degree_distribution(Partnership::Main).is_empty());
        assert_eq!(context.mean_degree(Partnership::Main), 0.0);
        assert_eq!(context.degree_moment(Partnership::Main, 2), 0.0);

        let edges = [
            (people[0], people[1], ()),
            (people[0], people[2], ()),
            (people[0], people[3], ()),
            (people[1], people[2], ()),
        ];
        context.add_edges(Partnership::Main, edges).unwrap();
        context.add_edges(Partnership::Casual, edges).unwrap();

        // Catch up Casual after edges exist.
        context.index_degree_counts(Partnership::Casual);
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            context.degree_distribution(Partnership::Casual)
        );
        // Degrees: p0=3, p1=2, p2=2, p3=1.
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 1, 2, 1]
        );
        assert_eq!(context.mean_degree(Partnership::Main), 2.0);
        assert_eq!(context.degree_moment(Partnership::Main, 2), 18.0 / 4.0);
        assert_eq!(context.degree_moment(Partnership::Casual, 2), 18.0 / 4.0);

        // Rejected bulk add rolls back without corrupting the index.
        let bad_batch = [(people[4], people[5], ()), (people[0], people[1], ())];
        assert!(context.add_edges(Partnership::Main, bad_batch).is_err());
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 1, 2, 1]
        );

        // Updating an existing edge does not change degrees; adding via upsert does.
        assert_eq!(
            context
                .add_or_update_edge(Partnership::Main, people[0], people[1], ())
                .unwrap(),
            Some(())
        );
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 1, 2, 1]
        );
        assert_eq!(
            context
                .add_or_update_edge(Partnership::Main, people[4], people[5], ())
                .unwrap(),
            None
        );
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 3, 2, 1]
        );

        // Removal and clear keep the index active and accurate.
        assert!(context
            .remove_edge(Partnership::Main, people[0], people[3])
            .is_some());
        assert_eq!(
            context.degree_distribution(Partnership::Main),
            vec![0, 2, 3]
        );

        context.clear_layer(Partnership::Main);
        assert!(context.degree_distribution(Partnership::Main).is_empty());
        assert_eq!(context.mean_degree(Partnership::Main), 0.0);
        assert_eq!(context.degree_moment(Partnership::Main, 2), 0.0);
        // Casual is untouched.
        assert_eq!(
            context.degree_distribution(Partnership::Casual),
            vec![0, 1, 2, 1]
        );

        // Adding edges after clear still updates the index.
        context
            .add_edge(Partnership::Main, people[0], people[1], ())
            .unwrap();
        assert_eq!(context.degree_distribution(Partnership::Main), vec![0, 2]);
        assert_eq!(context.mean_degree(Partnership::Main), 1.0);
        assert_eq!(context.degree_moment(Partnership::Main, u32::MAX), 1.0);

        // A panicking batch iterator rolls back the degree index as well as the edges.
        let panic_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let edges = std::iter::once((people[2], people[3], ())).chain(std::iter::once_with(
                || -> (PersonId, PersonId, ()) { panic!("iterator failed") },
            ));
            let _ = context.add_edges(Partnership::Main, edges);
        }));
        assert!(panic_result.is_err());
        assert_eq!(context.degree_distribution(Partnership::Main), vec![0, 2]);
        assert_eq!(context.mean_degree(Partnership::Main), 1.0);
    }

    #[test]
    fn filter_edges_by_neighbor_property() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.add_edge(Tagged, person1, person2, 1).unwrap();
        context.add_edge(Tagged, person1, person3, 3).unwrap();

        let old: Vec<_> = context
            .get_edges(Tagged, person1)
            .iter()
            .filter(|edge| context.match_entity(edge.neighbor, with!(Person, Age(3))))
            .collect();
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].neighbor, person3);
        assert_eq!(old[0].data, 3);
    }

    #[test]
    fn sample_edge_weighted() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.init_random(42);

        assert!(context
            .sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |e| e.data)
            .is_none());

        context
            .add_edge(Contact::Household, person1, person2, 0.0)
            .unwrap();
        context
            .add_edge(Contact::Household, person1, person3, 10.0)
            .unwrap();
        for _ in 0..20 {
            let edge = context
                .sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |e| e.data)
                .unwrap();
            assert_eq!(edge.neighbor, person3);
        }
    }

    #[test]
    fn sample_edge_uniform() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.init_random(42);

        assert!(context
            .sample_edge(NetworkTestRng, Tagged, person1)
            .is_none());
        context.add_edge(Tagged, person1, person2, 1).unwrap();
        context.add_edge(Tagged, person1, person3, 2).unwrap();

        let mut seen = [false; 2];
        for _ in 0..50 {
            let edge = context
                .sample_edge(NetworkTestRng, Tagged, person1)
                .unwrap();
            seen[edge.data as usize - 1] = true;
        }
        assert_eq!(seen, [true, true]);
    }

    #[test]
    fn sample_edge_weighted_all_zero_is_none_without_drawing() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        context.init_random(42);
        context
            .add_edge(Contact::Household, person1, person2, 0.0)
            .unwrap();
        context
            .add_edge(Contact::Household, person1, person3, 0.0)
            .unwrap();
        assert!(context
            .sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |e| e.data)
            .is_none());
        let next_draw: u64 = context.sample_range(NetworkTestRng, 0..u64::MAX);

        let mut untouched = Context::new();
        untouched.init_random(42);
        let expected_draw: u64 = untouched.sample_range(NetworkTestRng, 0..u64::MAX);
        assert_eq!(next_draw, expected_draw);
    }

    #[test]
    #[should_panic(expected = "edge weights must be nonnegative finite numbers")]
    fn sample_edge_weighted_negative_panics() {
        let (mut context, person1, person2) = setup();
        context.init_random(42);
        context
            .add_edge(Contact::Household, person1, person2, 1.0)
            .unwrap();
        let _ = context.sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |_| -1.0);
    }

    #[test]
    #[should_panic(expected = "edge weights must be nonnegative finite numbers")]
    fn sample_edge_weighted_nan_panics() {
        let (mut context, person1, person2) = setup();
        context.init_random(42);
        context
            .add_edge(Contact::Household, person1, person2, 1.0)
            .unwrap();
        let _ =
            context.sample_edge_weighted(NetworkTestRng, Contact::Household, person1, |_| f64::NAN);
    }

    define_network!(Partnership, Person, layers = { Main, Casual }, undirected);
    define_network!(
        WeightedUndirected,
        Person,
        layers = { Home, Work },
        undirected,
        data = f64,
        validate = |rate: &f64| (0.0..=1.0).contains(rate),
    );
    define_network!(SingleUndirected, Person, undirected);
    define_network!(SingleUndirectedData, Person, data = u32, undirected);

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    enum CustomUndirected {
        A,
        B,
    }
    crate::impl_network!(
        CustomUndirected,
        Person,
        layers = [CustomUndirected::A, CustomUndirected::B],
        undirected,
        data = f64,
    );

    #[test]
    fn undirected_metadata() {
        const {
            assert!(!Contact::UNDIRECTED);
            assert!(!Tagged::UNDIRECTED);
            assert!(Partnership::UNDIRECTED);
            assert!(WeightedUndirected::UNDIRECTED);
            assert!(SingleUndirected::UNDIRECTED);
            assert!(SingleUndirectedData::UNDIRECTED);
            assert!(CustomUndirected::UNDIRECTED);
        }
        assert_eq!(Partnership::ALL, &[Partnership::Main, Partnership::Casual]);
        assert_eq!(SingleUndirected::ALL, &[SingleUndirected]);
    }

    #[test]
    fn undirected_add_and_remove_edge() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();

        context
            .add_edge(WeightedUndirected::Home, person1, person2, 0.5)
            .unwrap();
        assert_eq!(
            context
                .get_edge(WeightedUndirected::Home, person1, person2)
                .unwrap()
                .data,
            0.5
        );
        assert_eq!(
            context
                .get_edge(WeightedUndirected::Home, person2, person1)
                .unwrap()
                .data,
            0.5
        );
        assert_eq!(context.get_edge_count(WeightedUndirected::Home), 1);
        assert_eq!(context.get_degree(WeightedUndirected::Home, person1), 1);
        assert_eq!(context.get_degree(WeightedUndirected::Home, person2), 1);

        // Adding the same pair in either order fails.
        assert!(matches!(
            context.add_edge(WeightedUndirected::Home, person1, person2, 0.5),
            Err(IxaError::EdgeAlreadyExists)
        ));
        assert!(matches!(
            context.add_edge(WeightedUndirected::Home, person2, person1, 0.5),
            Err(IxaError::EdgeAlreadyExists)
        ));
        // Self-loop and invalid data fail without mutating.
        assert!(matches!(
            context.add_edge(WeightedUndirected::Home, person1, person1, 0.5),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
        assert!(matches!(
            context.add_edge(WeightedUndirected::Home, person1, person3, 1.5),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(context.get_edge_count(WeightedUndirected::Home), 1);

        // Adding the same pair in another layer is allowed and stays independent.
        context
            .add_edge(WeightedUndirected::Work, person1, person2, 0.8)
            .unwrap();
        assert_eq!(context.get_edge_count(WeightedUndirected::Work), 1);

        // Removing from the reverse order removes both directions and returns `from -> to`,
        // leaving the other layer untouched.
        let removed = context
            .remove_edge(WeightedUndirected::Home, person2, person1)
            .unwrap();
        assert_eq!(removed.neighbor, person1);
        assert_eq!(removed.data, 0.5);
        assert!(context
            .get_edge(WeightedUndirected::Home, person1, person2)
            .is_none());
        assert!(context
            .get_edge(WeightedUndirected::Home, person2, person1)
            .is_none());
        assert_eq!(context.get_edge_count(WeightedUndirected::Home), 0);
        assert!(context
            .remove_edge(WeightedUndirected::Home, person1, person2)
            .is_none());
        assert_eq!(
            context
                .get_edge(WeightedUndirected::Work, person1, person2)
                .unwrap()
                .data,
            0.8
        );
        assert_eq!(
            context
                .get_edge(WeightedUndirected::Work, person2, person1)
                .unwrap()
                .data,
            0.8
        );
        assert_eq!(context.get_edge_count(WeightedUndirected::Work), 1);
    }

    #[test]
    fn undirected_add_edges_bulk() {
        let mut context = Context::new();
        let people: Vec<PersonId> = (0..5)
            .map(|_| context.add_entity(with!(Person, Age(0))).unwrap())
            .collect();
        context
            .add_edges(
                Partnership::Main,
                [(people[0], people[1], ()), (people[2], people[3], ())],
            )
            .unwrap();
        assert_eq!(context.get_edge_count(Partnership::Main), 2);
        assert!(context
            .get_edge(Partnership::Main, people[1], people[0])
            .is_some());
        assert!(context
            .get_edge(Partnership::Main, people[3], people[2])
            .is_some());

        // Reversed pair inside a batch fails atomically and rolls back earlier edges.
        let reversed_in_batch = [
            (people[0], people[4], ()),
            (people[1], people[2], ()),
            (people[2], people[1], ()),
        ];
        assert!(matches!(
            context.add_edges(Partnership::Main, reversed_in_batch),
            Err(IxaError::EdgeAlreadyExists)
        ));
        assert_eq!(context.get_edge_count(Partnership::Main), 2);
        assert!(context
            .get_edge(Partnership::Main, people[0], people[4])
            .is_none());

        // Reversed existing edge fails atomically.
        let reversed_existing = [(people[0], people[4], ()), (people[1], people[0], ())];
        assert!(matches!(
            context.add_edges(Partnership::Main, reversed_existing),
            Err(IxaError::EdgeAlreadyExists)
        ));
        assert_eq!(context.get_edge_count(Partnership::Main), 2);
    }

    #[test]
    fn undirected_update_and_upsert_edge() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let home = WeightedUndirected::Home;
        let work = WeightedUndirected::Work;

        // Seed the same pair in another layer to verify updates stay layer-scoped.
        context.add_edge(work, person1, person2, 0.9).unwrap();

        // add_or_update_edge adds both directions and returns None.
        assert_eq!(
            context
                .add_or_update_edge(home, person1, person2, 0.25)
                .unwrap(),
            None
        );
        context.add_edge(home, person1, person3, 0.5).unwrap();
        assert_eq!(context.get_edge_count(home), 2);
        assert_eq!(context.get_edge(home, person2, person1).unwrap().data, 0.25);

        // add_or_update_edge in reverse order updates both directions in place.
        assert_eq!(
            context
                .add_or_update_edge(home, person2, person1, 0.75)
                .unwrap(),
            Some(0.25)
        );
        assert_eq!(context.get_edge(home, person1, person2).unwrap().data, 0.75);
        assert_eq!(context.get_edge(home, person2, person1).unwrap().data, 0.75);
        assert_eq!(context.get_edge(work, person1, person2).unwrap().data, 0.9);
        assert_eq!(context.get_edge(work, person2, person1).unwrap().data, 0.9);
        assert_eq!(context.get_edge_count(home), 2);
        let p1_neighbors: Vec<_> = context
            .get_edges(home, person1)
            .iter()
            .map(|e| (e.neighbor, e.data))
            .collect();
        assert_eq!(p1_neighbors, vec![(person2, 0.75), (person3, 0.5)]);

        // update_edge runs the closure once and updates both directions.
        let mut calls = 0;
        assert!(context
            .update_edge(home, person2, person1, |rate| {
                calls += 1;
                *rate -= 0.25;
            })
            .unwrap());
        assert_eq!(calls, 1);
        assert_eq!(context.get_edge(home, person1, person2).unwrap().data, 0.5);
        assert_eq!(context.get_edge(home, person2, person1).unwrap().data, 0.5);
        assert_eq!(context.get_edge(work, person1, person2).unwrap().data, 0.9);
        assert_eq!(context.get_edge(work, person2, person1).unwrap().data, 0.9);

        // Rejected update leaves both directions unchanged.
        assert!(matches!(
            context.update_edge(home, person1, person2, |rate| *rate = 2.0),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(context.get_edge(home, person1, person2).unwrap().data, 0.5);
        assert_eq!(context.get_edge(home, person2, person1).unwrap().data, 0.5);

        // Nonexistent edge does not call the closure.
        assert!(!context
            .update_edge(home, person2, person3, |_| panic!("called"))
            .unwrap());

        // Rejected upsert leaves everything unchanged.
        assert!(matches!(
            context.add_or_update_edge(home, person1, person1, 0.5),
            Err(IxaError::CannotMakeEdgeToSelf)
        ));
        assert!(matches!(
            context.add_or_update_edge(home, person2, person3, 1.5),
            Err(IxaError::InvalidEdgeData { .. })
        ));
        assert_eq!(context.get_edge_count(home), 2);
    }

    #[test]
    fn undirected_layer_view_iter_and_counts() {
        let (mut context, person1, person2) = setup();
        let person3 = context.add_entity(with!(Person, Age(3))).unwrap();
        let person4 = context.add_entity(with!(Person, Age(4))).unwrap();

        // Add edges with higher id first and lower id first.
        context
            .add_edge(WeightedUndirected::Home, person3, person1, 0.5)
            .unwrap();
        context
            .add_edge(WeightedUndirected::Home, person1, person2, 0.25)
            .unwrap();
        context
            .add_edge(WeightedUndirected::Home, person3, person2, 0.75)
            .unwrap();

        let layer = context.get_layer(WeightedUndirected::Home);
        assert_eq!(layer.edge_count(), 3);
        assert_eq!(context.get_edge_count(WeightedUndirected::Home), 3);
        assert_eq!(layer.get_degree(person1), 2);
        assert_eq!(layer.get_degree(person2), 2);
        assert_eq!(layer.get_degree(person3), 2);
        assert_eq!(layer.get_degree(person4), 0);
        assert_eq!(
            context.degree_distribution(WeightedUndirected::Home),
            vec![0, 0, 3]
        );
        assert_eq!(layer.degree_distribution(), vec![0, 0, 3]);
        assert_eq!(layer.mean_degree(), 2.0);
        assert_eq!(layer.degree_moment(2), 4.0);

        // `iter()` yields each pair once, from lower id to higher id.
        let pairs: Vec<(PersonId, PersonId, f64)> = layer
            .iter()
            .map(|(source, edge)| (source, edge.neighbor, edge.data))
            .collect();
        assert_eq!(
            pairs,
            vec![
                (person1, person3, 0.5),
                (person1, person2, 0.25),
                (person2, person3, 0.75),
            ]
        );
        assert_eq!(layer.iter().count(), layer.edge_count());
        assert_eq!(
            layer
                .iter_bidi()
                .map(|(s, e)| (s, e.neighbor, e.data))
                .collect::<Vec<_>>(),
            pairs
        );

        // Empty layer.
        let work = context.get_layer(WeightedUndirected::Work);
        assert_eq!(work.edge_count(), 0);
        assert_eq!(work.iter().count(), 0);

        context.clear_layer(WeightedUndirected::Home);
        assert_eq!(context.get_edge_count(WeightedUndirected::Home), 0);
        assert_eq!(
            context.get_layer(WeightedUndirected::Home).iter().count(),
            0
        );
    }
}
