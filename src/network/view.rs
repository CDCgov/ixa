/*!

`LayerView<N>` is the public read-only handle on one layer's `LayerStorage`.

*/

use super::degree::DegreeDistribution;
use super::edge::Edge;
use super::registry::Network;
use super::storage::LayerStorage;
use crate::entity::EntityId;

/// A read-only view of one layer of a network, from
/// [`get_layer`](crate::network::ContextNetworkExt::get_layer). The layer is found once,
/// so reading many entities through a view is faster than the same calls on the context.
pub struct LayerView<'a, N: Network> {
    storage: &'a LayerStorage<N::Entity, N::Data>,
    population: usize,
}

// Derives would require `N: Clone` and `N: Copy` bounds the view does not need.
impl<N: Network> Clone for LayerView<'_, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<N: Network> Copy for LayerView<'_, N> {}

impl<'a, N: Network> LayerView<'a, N> {
    pub(super) fn new(storage: &'a LayerStorage<N::Entity, N::Data>, population: usize) -> Self {
        Self {
            storage,
            population,
        }
    }

    /// The number of edges in the layer (each direction in a directed network, each pair
    /// in an undirected network).
    #[must_use]
    pub fn edge_count(&self) -> usize {
        let count = self.storage.edge_count();
        if N::UNDIRECTED {
            debug_assert_eq!(count % 2, 0);
            count / 2
        } else {
            count
        }
    }

    /// Every edge in the layer with its source, by source id and then in the order of
    /// [`get_edges`](Self::get_edges). In an undirected network, each connected pair
    /// appears once, with the lower id as source.
    #[allow(clippy::type_complexity)]
    pub fn iter(
        &self,
    ) -> impl Iterator<Item = (EntityId<N::Entity>, &'a Edge<N::Entity, N::Data>)> {
        self.storage
            .iter()
            .filter(|(source, edge)| !N::UNDIRECTED || *source < edge.neighbor)
    }

    /// One direction of every connected pair: the edges from a lower id to a higher one,
    /// so each edge added with the bidi methods comes up once. On an undirected network,
    /// [`iter`](Self::iter) already yields each pair once.
    #[allow(clippy::type_complexity)]
    pub fn iter_bidi(
        &self,
    ) -> impl Iterator<Item = (EntityId<N::Entity>, &'a Edge<N::Entity, N::Data>)> {
        self.storage
            .iter()
            .filter(|(source, edge)| *source < edge.neighbor)
    }

    /// The outgoing edges of `entity`, empty if it has none.
    #[must_use]
    pub fn get_edges(&self, entity: EntityId<N::Entity>) -> &'a [Edge<N::Entity, N::Data>] {
        self.storage.get_edges(entity)
    }

    /// The edge from `from` to `to`, if any.
    #[must_use]
    pub fn get_edge(
        &self,
        from: EntityId<N::Entity>,
        to: EntityId<N::Entity>,
    ) -> Option<&'a Edge<N::Entity, N::Data>> {
        self.storage.get_edge(from, to)
    }

    /// The number of outgoing edges of `entity`.
    #[must_use]
    pub fn get_degree(&self, entity: EntityId<N::Entity>) -> usize {
        self.storage.get_edges(entity).len()
    }

    /// The out-degree distribution of the layer over the whole population (including
    /// degree-0 entities).
    #[must_use]
    pub fn degree_distribution(&self) -> DegreeDistribution {
        self.storage.degree_distribution(self.population)
    }

    /// The mean out-degree across the whole population, or `None` when there are no
    /// entities of this type. Runs in O(1) time.
    #[must_use]
    pub fn mean_degree(&self) -> Option<f64> {
        self.storage.mean_degree(self.population)
    }
}
