/*!

`LayerStorage<E, D>` holds the adjacency lists of one layer: a `Vec<Edge<E, D>>` per
entity, indexed by `EntityId<E>` and grown as needed, like a property column. It
enforces one edge per (source, neighbor) pair and nothing else; the rest of the rules
live in the public API.

A [`Batch`] appends many edges at once: all of them or none, with the uniqueness check
of a long list done once at the end instead of once per edge.

*/

use crate::entity::{Entity, EntityId};
use crate::network::edge::Edge;
use crate::IxaError;

/// A batch scans a list for a duplicate on each append up to this length, and checks a
/// longer list once at the end. Scanning per append is quadratic in the length of a list,
/// but cheaper than the bookkeeping of a deferred check while the list is short.
const DEFERRED_CHECK_LENGTH: usize = 32;

/// `clear` visits only the lists filled since the last clear while there are at most one
/// per this many lists (or `FILLED_LOG_MINIMUM`, if larger). The cap bounds the log at a
/// byte per list; past it `clear` walks every list, which is then only a few times slower.
const FILLED_LOG_SHARE: usize = 8;
const FILLED_LOG_MINIMUM: usize = 1024;

/// Optional histogram of positive out-degrees for a layer.
///
/// When enabled, `counts[d]` holds the number of entities with `d` outgoing edges,
/// `counts[0]` is `0` whenever `counts` is non-empty, trailing zeros are trimmed so
/// `counts` is empty when there are no edges, and `source_count` equals
/// `counts.iter().sum()`.
#[derive(Debug, Default)]
struct DegreeIndex {
    counts: Vec<usize>,
    source_count: usize,
}

impl DegreeIndex {
    fn from_lists<E: Entity, D>(lists: &[Vec<Edge<E, D>>]) -> Self {
        let mut counts = Vec::new();
        let mut source_count = 0;
        for list in lists {
            let degree = list.len();
            if degree == 0 {
                continue;
            }
            source_count += 1;
            if degree >= counts.len() {
                counts.resize(degree + 1, 0);
            }
            counts[degree] += 1;
        }
        Self {
            counts,
            source_count,
        }
    }

    fn on_increment(&mut self, old_degree: usize) {
        let new_degree = old_degree + 1;
        if old_degree == 0 {
            self.source_count += 1;
        } else {
            self.counts[old_degree] -= 1;
        }
        if new_degree >= self.counts.len() {
            self.counts.resize(new_degree + 1, 0);
        }
        self.counts[new_degree] += 1;
    }

    fn on_decrement(&mut self, old_degree: usize) {
        debug_assert!(old_degree >= 1);
        let new_degree = old_degree - 1;
        self.counts[old_degree] -= 1;
        if new_degree == 0 {
            self.source_count -= 1;
        } else {
            self.counts[new_degree] += 1;
        }
        while self.counts.last() == Some(&0) {
            self.counts.pop();
        }
    }

    fn clear(&mut self) {
        self.counts.clear();
        self.source_count = 0;
    }

    fn average(&self, term: impl Fn(f64) -> f64) -> f64 {
        debug_assert!(self.source_count > 0);
        let mut sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate().skip(1) {
            if count == 0 {
                continue;
            }
            sum += count as f64 * term(degree as f64);
        }
        sum / self.source_count as f64
    }
}

pub(super) struct LayerStorage<E: Entity, D> {
    lists: Vec<Vec<Edge<E, D>>>,
    /// The total length of `lists`, kept in step by everything that adds or removes an edge.
    edge_count: usize,
    /// The index of every list that went from empty to holding an edge since the last
    /// `clear`, so every list with an edge is in it (as may be emptied ones, and repeats).
    /// `None` once there are too many to be worth keeping, until the next `clear`.
    filled: Option<Vec<usize>>,
    /// Optional per-degree counts enabled via `index_degree_counts`.
    degree_index: Option<DegreeIndex>,
}

impl<E: Entity, D> Default for LayerStorage<E, D> {
    fn default() -> Self {
        Self {
            lists: Vec::new(),
            edge_count: 0,
            filled: Some(Vec::new()),
            degree_index: None,
        }
    }
}

impl<E: Entity, D> LayerStorage<E, D> {
    /// Inserts `edge` into the list of `from`, or fails if `from` already has an edge
    /// to the same neighbor.
    pub fn add_edge(&mut self, from: EntityId<E>, edge: Edge<E, D>) -> Result<(), IxaError> {
        if self.position(from, edge.neighbor).is_some() {
            return Err(IxaError::EdgeAlreadyExists);
        }
        self.push_unchecked(from, edge);
        Ok(())
    }

    /// Appends `edge` to the list of `from` without the uniqueness check. The caller
    /// must have checked.
    pub fn push_unchecked(&mut self, from: EntityId<E>, edge: Edge<E, D>) {
        self.append(from, edge);
        self.edge_count += 1;
    }

    /// Appends `edge` to the list of `from` and leaves `edge_count` to the caller.
    fn append(&mut self, from: EntityId<E>, edge: Edge<E, D>) {
        let index = from.0;
        if index >= self.lists.len() {
            self.lists.resize_with(index + 1, Vec::new);
        }
        let old_degree = self.lists[index].len();
        if old_degree == 0 {
            self.note_filled(index);
        }
        self.lists[index].push(edge);
        if let Some(degree_index) = &mut self.degree_index {
            degree_index.on_increment(old_degree);
        }
    }

    fn note_filled(&mut self, index: usize) {
        let Some(filled) = &mut self.filled else {
            return;
        };
        let limit = FILLED_LOG_MINIMUM.max(self.lists.len() / FILLED_LOG_SHARE);
        if filled.len() < limit {
            filled.push(index);
        } else {
            self.filled = None;
        }
    }

    /// Starts a batch expected to append about `expected` edges.
    pub fn batch(&mut self, expected: usize) -> Batch<'_, E, D> {
        Batch {
            storage: self,
            appended: Vec::with_capacity(expected),
            unchecked: Vec::new(),
        }
    }

    /// Removes and returns the edge from `from` to `to`, if any. The order of the
    /// remaining edges of `from` is not preserved.
    pub fn remove_edge(&mut self, from: EntityId<E>, to: EntityId<E>) -> Option<Edge<E, D>> {
        let pos = self.position(from, to)?;
        Some(self.remove_at(from, pos))
    }

    /// The index of the edge from `from` to `to` in the list of `from`, if any.
    pub fn position(&self, from: EntityId<E>, to: EntityId<E>) -> Option<usize> {
        self.get_edges(from)
            .iter()
            .position(|edge| edge.neighbor == to)
    }

    /// The data of the edge at `pos`, a position from [`position`](Self::position).
    pub fn data_at_mut(&mut self, from: EntityId<E>, pos: usize) -> &mut D {
        &mut self.lists[from.0][pos].data
    }

    /// Swap-removes the edge at `pos`, a position from [`position`](Self::position).
    pub fn remove_at(&mut self, from: EntityId<E>, pos: usize) -> Edge<E, D> {
        self.edge_count -= 1;
        let list = &mut self.lists[from.0];
        let old_degree = list.len();
        let edge = list.swap_remove(pos);
        if let Some(degree_index) = &mut self.degree_index {
            degree_index.on_decrement(old_degree);
        }
        edge
    }

    pub fn get_edge(&self, from: EntityId<E>, to: EntityId<E>) -> Option<&Edge<E, D>> {
        self.get_edges(from).iter().find(|edge| edge.neighbor == to)
    }

    pub fn get_edge_mut(&mut self, from: EntityId<E>, to: EntityId<E>) -> Option<&mut Edge<E, D>> {
        self.lists
            .get_mut(from.0)?
            .iter_mut()
            .find(|edge| edge.neighbor == to)
    }

    /// The outgoing edges of `from`, empty if it has none.
    pub fn get_edges(&self, from: EntityId<E>) -> &[Edge<E, D>] {
        self.lists.get(from.0).map_or(&[], Vec::as_slice)
    }

    /// The number of edges, counting each direction.
    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// Every edge with its source, by source id and then in list order.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId<E>, &Edge<E, D>)> {
        self.lists.iter().enumerate().flat_map(|(index, list)| {
            let source = EntityId::new(index);
            list.iter().map(move |edge| (source, edge))
        })
    }

    /// Entities among ids `0..population` with exactly `degree` outgoing edges.
    pub fn find_entities_by_degree(&self, degree: usize, population: usize) -> Vec<EntityId<E>> {
        (0..population)
            .map(EntityId::new)
            .filter(|&id| self.get_edges(id).len() == degree)
            .collect()
    }

    /// Enables incremental degree-count indexing for this layer, catching up from any
    /// existing edges. Idempotent if already enabled.
    pub fn index_degree_counts(&mut self) {
        if self.degree_index.is_some() {
            return;
        }
        let degree_index = if self.edge_count == 0 {
            DegreeIndex::default()
        } else {
            DegreeIndex::from_lists(&self.lists)
        };
        self.degree_index = Some(degree_index);
    }

    /// Counts of entities with at least one outgoing edge, by out-degree: `result[d]` is
    /// the number of entities with degree `d` (`result[0]` is `0` when non-empty), or
    /// empty when the layer has no edges.
    pub fn degree_distribution(&self) -> Vec<usize> {
        if let Some(degree_index) = &self.degree_index {
            return degree_index.counts.clone();
        }
        if self.edge_count == 0 {
            return Vec::new();
        }
        DegreeIndex::from_lists(&self.lists).counts
    }

    /// The mean out-degree of entities with at least one outgoing edge, or `0.0` when the
    /// layer has no edges.
    pub fn mean_degree(&self) -> f64 {
        if self.edge_count == 0 {
            return 0.0;
        }
        let connected = match &self.degree_index {
            Some(degree_index) => degree_index.source_count,
            None => self.lists.iter().filter(|list| !list.is_empty()).count(),
        };
        debug_assert!(connected > 0);
        self.edge_count as f64 / connected as f64
    }

    /// The `order`-th raw moment of the out-degree distribution over entities with at
    /// least one outgoing edge, or `0.0` when the layer has no edges.
    pub fn degree_moment(&self, order: u32) -> f64 {
        if self.edge_count == 0 {
            return 0.0;
        }
        match order {
            0 => 1.0,
            1 => self.mean_degree(),
            2 => self.average_degree_term(|degree| degree * degree),
            3 => self.average_degree_term(|degree| degree * degree * degree),
            4 => self.average_degree_term(|degree| {
                let squared = degree * degree;
                squared * squared
            }),
            _ => match i32::try_from(order) {
                Ok(exponent) => self.average_degree_term(|degree| degree.powi(exponent)),
                Err(_) => {
                    let exponent = f64::from(order);
                    self.average_degree_term(|degree| degree.powf(exponent))
                }
            },
        }
    }

    fn average_degree_term(&self, term: impl Fn(f64) -> f64) -> f64 {
        if let Some(degree_index) = &self.degree_index {
            return degree_index.average(term);
        }
        let mut sum = 0.0;
        let mut connected = 0_usize;
        for list in &self.lists {
            let degree = list.len();
            if degree == 0 {
                continue;
            }
            connected += 1;
            sum += term(degree as f64);
        }
        debug_assert!(connected > 0);
        sum / connected as f64
    }

    /// Removes every edge. Each entity's list keeps its allocation, so re-adding the
    /// edges later (reopening a closed setting) does not reallocate.
    pub fn clear(&mut self) {
        if let Some(filled) = &mut self.filled {
            for &index in filled.iter() {
                self.lists[index].clear();
            }
            filled.clear();
        } else {
            for list in &mut self.lists {
                list.clear();
            }
            self.filled = Some(Vec::new());
        }
        self.edge_count = 0;
        if let Some(degree_index) = &mut self.degree_index {
            degree_index.clear();
        }
    }
}

/// Edges being appended to a layer together. Dropping the batch removes them again, so an
/// error or a panic part way through leaves the layer as it was; [`commit`](Self::commit)
/// keeps them.
pub(super) struct Batch<'a, E: Entity, D> {
    storage: &'a mut LayerStorage<E, D>,
    /// The source of every edge appended so far, one entry per edge.
    appended: Vec<usize>,
    /// The source of every edge appended without a uniqueness check, one entry per edge.
    unchecked: Vec<usize>,
}

impl<E: Entity, D> Batch<'_, E, D> {
    /// Appends `edge` to the list of `from`. A duplicate in a short list fails here; one
    /// in a long list fails in [`commit`](Self::commit).
    pub fn push(&mut self, from: EntityId<E>, edge: Edge<E, D>) -> Result<(), IxaError> {
        let length = self.storage.get_edges(from).len();
        if length < DEFERRED_CHECK_LENGTH {
            if self.storage.position(from, edge.neighbor).is_some() {
                return Err(IxaError::EdgeAlreadyExists);
            }
        } else {
            self.unchecked.push(from.0);
        }
        self.storage.append(from, edge);
        self.appended.push(from.0);
        Ok(())
    }

    /// Keeps the appended edges if no list ends up with two edges to one neighbor, and
    /// removes them all otherwise.
    pub fn commit(mut self) -> Result<(), IxaError> {
        self.unchecked.sort_unstable();
        let mut neighbors = Vec::new();
        for run in self.unchecked.chunk_by(|left, right| left == right) {
            let list = &self.storage.lists[run[0]];
            if tail_has_duplicate(list, run.len(), &mut neighbors) {
                return Err(IxaError::EdgeAlreadyExists);
            }
        }
        // Counted once here, not per edge: nothing can read the count during a batch.
        self.storage.edge_count += self.appended.len();
        self.appended.clear();
        Ok(())
    }
}

impl<E: Entity, D> Drop for Batch<'_, E, D> {
    fn drop(&mut self) {
        // Every entry stands for one edge at the end of its source's list.
        for &source in &self.appended {
            let list = &mut self.storage.lists[source];
            let old_degree = list.len();
            list.pop();
            if let Some(degree_index) = &mut self.storage.degree_index {
                degree_index.on_decrement(old_degree);
            }
        }
    }
}

/// Whether any of the last `unchecked` edges of `list` repeats the neighbor of an earlier
/// edge. The edges before them are known to be distinct. `neighbors` is scratch space.
fn tail_has_duplicate<E: Entity, D>(
    list: &[Edge<E, D>],
    unchecked: usize,
    neighbors: &mut Vec<usize>,
) -> bool {
    // A few new edges are cheaper to look up one by one than sorting the whole list.
    if unchecked <= list.len().ilog2() as usize {
        for position in (list.len() - unchecked)..list.len() {
            let neighbor = list[position].neighbor;
            if list[..position]
                .iter()
                .any(|edge| edge.neighbor == neighbor)
            {
                return true;
            }
        }
        return false;
    }
    neighbors.clear();
    neighbors.extend(list.iter().map(|edge| edge.neighbor.0));
    neighbors.sort_unstable();
    neighbors.windows(2).any(|pair| pair[0] == pair[1])
}

#[cfg(test)]
mod tests {
    use super::{LayerStorage, DEFERRED_CHECK_LENGTH, FILLED_LOG_MINIMUM};
    use crate::network::edge::Edge;
    use crate::{define_entity, IxaError};

    define_entity!(Person);

    fn edge(neighbor: usize) -> Edge<Person, ()> {
        Edge {
            neighbor: PersonId::new(neighbor),
            data: (),
        }
    }

    /// Entity 0 with an edge to each of `1..=degree`.
    fn hub(degree: usize) -> LayerStorage<Person, ()> {
        let mut storage = LayerStorage::default();
        let mut batch = storage.batch(degree);
        for neighbor in 1..=degree {
            batch.push(PersonId::new(0), edge(neighbor)).unwrap();
        }
        batch.commit().unwrap();
        storage
    }

    fn add_to_hub(storage: &mut LayerStorage<Person, ()>, neighbors: &[usize]) -> bool {
        let mut batch = storage.batch(neighbors.len());
        for &neighbor in neighbors {
            match batch.push(PersonId::new(0), edge(neighbor)) {
                Ok(()) => {}
                Err(IxaError::EdgeAlreadyExists) => return false,
                Err(error) => panic!("unexpected error {error}"),
            }
        }
        batch.commit().is_ok()
    }

    #[test]
    fn batch_keeps_distinct_edges_of_a_long_list() {
        let degree = DEFERRED_CHECK_LENGTH * 4;
        let storage = hub(degree);
        let neighbors: Vec<usize> = storage
            .get_edges(PersonId::new(0))
            .iter()
            .map(|edge| edge.neighbor.0)
            .collect();
        assert_eq!(neighbors, (1..=degree).collect::<Vec<_>>());
    }

    #[test]
    fn batch_rejects_a_duplicate_in_a_long_list() {
        let degree = DEFERRED_CHECK_LENGTH * 4;
        let mut storage = hub(degree);
        let many_new: Vec<usize> = (degree + 1..=degree * 2).collect();

        // One new edge is looked up, many are checked by sorting: both must catch a
        // repeat of an existing neighbor and a repeat within the batch.
        let mut repeats_existing = many_new.clone();
        repeats_existing.push(degree / 2);
        let mut repeats_itself = many_new.clone();
        repeats_itself.push(degree + 1);
        for rejected in [vec![degree], repeats_existing, repeats_itself] {
            assert!(!add_to_hub(&mut storage, &rejected));
            assert_eq!(storage.get_edges(PersonId::new(0)).len(), degree);
        }

        assert!(add_to_hub(&mut storage, &[degree * 2 + 1]));
        assert!(add_to_hub(&mut storage, &many_new));
        assert_eq!(storage.get_edges(PersonId::new(0)).len(), degree * 2 + 1);
    }

    #[test]
    fn edge_count_matches_the_lists_through_mixed_changes() {
        let mut storage: LayerStorage<Person, ()> = LayerStorage::default();
        let population = 40;
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = |bound: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % bound
        };
        for step in 0..5_000 {
            let from = PersonId::new(next(population));
            let to = next(population);
            match next(10) {
                0..=4 => {
                    let _ = storage.add_edge(from, edge(to));
                }
                5..=6 => {
                    let _ = storage.remove_edge(from, PersonId::new(to));
                }
                7..=8 => {
                    // A batch of a few edges, some of which repeat and roll it back.
                    let mut batch = storage.batch(4);
                    let mut accepted = true;
                    for _ in 0..4 {
                        let neighbor = next(population);
                        accepted = accepted && batch.push(from, edge(neighbor)).is_ok();
                    }
                    if accepted {
                        let _ = batch.commit();
                    }
                }
                _ => {
                    if step % 500 == 0 {
                        storage.clear();
                        assert!(storage.lists.iter().all(Vec::is_empty));
                    }
                }
            }
            let total: usize = storage.lists.iter().map(Vec::len).sum();
            assert_eq!(storage.edge_count(), total);
            assert_eq!(storage.iter().count(), total);
        }
        assert!(storage.edge_count() > 0);
    }

    fn assert_cleared(storage: &LayerStorage<Person, ()>) {
        assert!(storage.lists.iter().all(Vec::is_empty));
        assert_eq!(storage.edge_count(), 0);
        assert_eq!(storage.filled, Some(Vec::new()));
    }

    #[test]
    fn clear_visits_only_the_filled_lists_of_a_sparse_layer() {
        let mut storage: LayerStorage<Person, ()> = LayerStorage::default();
        let population = FILLED_LOG_MINIMUM * 100;
        storage.push_unchecked(PersonId::new(population - 1), edge(0));
        storage.push_unchecked(PersonId::new(7), edge(8));
        storage.push_unchecked(PersonId::new(7), edge(9));
        // Emptied and filled again: listed twice, which only costs a second visit.
        storage.remove_edge(PersonId::new(population - 1), PersonId::new(0));
        storage.push_unchecked(PersonId::new(population - 1), edge(1));
        assert_eq!(
            storage.filled,
            Some(vec![population - 1, 7, population - 1])
        );

        storage.clear();
        assert_cleared(&storage);
    }

    #[test]
    fn clear_walks_every_list_once_too_many_were_filled() {
        let mut storage: LayerStorage<Person, ()> = LayerStorage::default();
        let population = FILLED_LOG_MINIMUM * 4;
        for index in 0..population {
            storage.push_unchecked(PersonId::new(index), edge(index + 1));
        }
        assert_eq!(storage.filled, None);
        // An edge added while fills are not tracked must still be cleared.
        storage.push_unchecked(PersonId::new(population + 5), edge(0));

        storage.clear();
        assert_cleared(&storage);

        // Tracking starts again after the clear.
        storage.push_unchecked(PersonId::new(3), edge(4));
        assert_eq!(storage.filled, Some(vec![3]));
        storage.clear();
        assert_cleared(&storage);
    }

    #[test]
    fn clear_removes_the_edges_of_a_committed_and_a_dropped_batch() {
        let mut storage: LayerStorage<Person, ()> = LayerStorage::default();
        let mut batch = storage.batch(2);
        batch.push(PersonId::new(2), edge(3)).unwrap();
        batch.push(PersonId::new(4), edge(5)).unwrap();
        batch.commit().unwrap();
        let mut batch = storage.batch(1);
        batch.push(PersonId::new(6), edge(7)).unwrap();
        drop(batch);
        assert_eq!(storage.edge_count(), 2);

        storage.clear();
        assert_cleared(&storage);
    }

    #[test]
    fn dropped_batch_removes_its_edges_from_every_list() {
        let mut storage = hub(DEFERRED_CHECK_LENGTH * 2);
        let mut batch = storage.batch(3);
        batch.push(PersonId::new(0), edge(1000)).unwrap();
        batch.push(PersonId::new(5), edge(0)).unwrap();
        batch.push(PersonId::new(0), edge(1001)).unwrap();
        drop(batch);
        assert_eq!(
            storage.get_edges(PersonId::new(0)).len(),
            DEFERRED_CHECK_LENGTH * 2
        );
        assert!(storage.get_edges(PersonId::new(5)).is_empty());
    }

    #[test]
    fn dropped_batch_restores_degree_index() {
        let mut storage = hub(DEFERRED_CHECK_LENGTH * 2);
        storage.index_degree_counts();
        let before_distribution = storage.degree_distribution();
        let before_mean = storage.mean_degree();
        let before_second = storage.degree_moment(2);

        let mut batch = storage.batch(3);
        batch.push(PersonId::new(0), edge(1000)).unwrap();
        batch.push(PersonId::new(5), edge(0)).unwrap();
        batch.push(PersonId::new(0), edge(1001)).unwrap();
        drop(batch);

        assert_eq!(storage.degree_distribution(), before_distribution);
        assert_eq!(storage.mean_degree(), before_mean);
        assert_eq!(storage.degree_moment(2), before_second);
        assert_eq!(storage.degree_index.as_ref().unwrap().source_count, 1);
    }

    #[test]
    fn degree_index_matches_unindexed_through_mixed_changes() {
        let mut indexed: LayerStorage<Person, ()> = LayerStorage::default();
        indexed.index_degree_counts();
        let mut unindexed: LayerStorage<Person, ()> = LayerStorage::default();
        let mut caught_up: LayerStorage<Person, ()> = LayerStorage::default();

        let population = 40;
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = |bound: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % bound
        };

        for step in 0..5_000 {
            if step == 1_234 {
                // Enable indexing mid-way and verify idempotency.
                caught_up.index_degree_counts();
                caught_up.index_degree_counts();
            }
            let from = PersonId::new(next(population));
            let to = next(population);
            match next(10) {
                0..=4 => {
                    let _ = indexed.add_edge(from, edge(to));
                    let _ = unindexed.add_edge(from, edge(to));
                    let _ = caught_up.add_edge(from, edge(to));
                }
                5..=6 => {
                    let _ = indexed.remove_edge(from, PersonId::new(to));
                    let _ = unindexed.remove_edge(from, PersonId::new(to));
                    let _ = caught_up.remove_edge(from, PersonId::new(to));
                }
                7..=8 => {
                    let neighbors: Vec<usize> = (0..4).map(|_| next(population)).collect();
                    for storage in [&mut indexed, &mut unindexed, &mut caught_up] {
                        let mut batch = storage.batch(4);
                        let mut accepted = true;
                        for &neighbor in &neighbors {
                            accepted = accepted && batch.push(from, edge(neighbor)).is_ok();
                        }
                        if accepted {
                            let _ = batch.commit();
                        }
                    }
                }
                _ => {
                    if step % 500 == 0 {
                        indexed.clear();
                        unindexed.clear();
                        caught_up.clear();
                        assert!(indexed.degree_index.is_some());
                    }
                }
            }

            let expected_dist = unindexed.degree_distribution();
            assert_eq!(indexed.degree_distribution(), expected_dist);
            assert_eq!(caught_up.degree_distribution(), expected_dist);

            let degree_index = indexed.degree_index.as_ref().unwrap();
            assert_ne!(degree_index.counts.last(), Some(&0));
            if degree_index.source_count == 0 {
                assert!(degree_index.counts.is_empty());
            } else {
                assert_eq!(degree_index.counts[0], 0);
                assert_eq!(
                    degree_index.counts.iter().sum::<usize>(),
                    degree_index.source_count
                );
            }

            assert_eq!(indexed.mean_degree(), unindexed.mean_degree());
            assert_eq!(caught_up.mean_degree(), unindexed.mean_degree());
            for order in 0..=5 {
                let expected = unindexed.degree_moment(order);
                let actual = indexed.degree_moment(order);
                let actual_caught_up = caught_up.degree_moment(order);
                let tolerance = 1e-12_f64.max(expected.abs() * 1e-12);
                assert!(
                    (actual - expected).abs() <= tolerance,
                    "step {step} order {order}: indexed {actual} != unindexed {expected}"
                );
                assert!(
                    (actual_caught_up - expected).abs() <= tolerance,
                    "step {step} order {order}: caught_up {actual_caught_up} != unindexed {expected}"
                );
            }
        }
    }
}
