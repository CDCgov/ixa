//! Random graph generators.

use ixa::{HashSet, HashSetExt, IxaError};
use rand::{Rng, RngExt};

/// An undirected graph with no self-loops or duplicate edges.
///
/// Vertices are indexed from `0` to `n - 1`; isolated vertices are included.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct SimpleGraph {
    n: usize,
    edges: Vec<(usize, usize)>,
}

impl SimpleGraph {
    /// Creates a simple graph with `n` vertices and the given edges.
    ///
    /// Edges are treated as undirected and stored in sorted order.
    ///
    /// # Errors
    /// Returns [`IxaError::InvalidSimpleGraph`](crate::IxaError::InvalidSimpleGraph)
    /// if an edge is a self-loop, is duplicated, or refers to a vertex outside `0..n`.
    pub fn new(
        n: usize,
        edges: impl IntoIterator<Item = (usize, usize)>,
    ) -> Result<SimpleGraph, IxaError> {
        let mut edges: Vec<_> = edges.into_iter().collect();

        // sort edges
        for (left, right) in &mut edges {
            if left > right {
                std::mem::swap(left, right);
            }
        }
        edges.sort_unstable();

        let mut previous = None;
        for edge in &edges {
            // check for self-loops
            if edge.0 == edge.1 {
                return Err(IxaError::InvalidSimpleGraph {
                    message: "self-loop".into(),
                });
            }

            // check for duplicate edges
            if Some(edge) == previous {
                return Err(IxaError::InvalidSimpleGraph {
                    message: "duplicate edge".into(),
                });
            }
            previous = Some(edge);

            // check for out of bounds indices
            if edge.1 >= n {
                return Err(IxaError::InvalidSimpleGraph {
                    message: "vertex index greater than graph size".into(),
                });
            }
        }

        Ok(SimpleGraph { n, edges })
    }

    /// Returns the number of vertices, including isolated vertices.
    pub fn n(&self) -> usize {
        self.n
    }

    /// Returns the graph's undirected edges.
    ///
    /// Each edge is stored with its smaller vertex index first.
    pub fn edges(&self) -> &[(usize, usize)] {
        &self.edges
    }
}

fn validate_probability(p: f64) -> Result<(), IxaError> {
    if p.is_finite() && (0.0..=1.0).contains(&p) {
        Ok(())
    } else {
        Err(IxaError::InvalidProbability { probability: p })
    }
}

/// Erdos-Renyi G(n, p) graph, of size `n` with probability `p` that any two
/// vertices are connected.
///
/// The Batagelj–Brandes geometric-skipping algorithm is O(n) time.
pub fn erdos_renyi_gnp<R: Rng + ?Sized>(
    n: usize,
    p: f64,
    rng: &mut R,
) -> Result<SimpleGraph, IxaError> {
    validate_probability(p)?;

    if n == 0 || n == 1 || p == 0.0 {
        return Ok(SimpleGraph { n, edges: vec![] });
    }

    if p == 1.0 {
        let mut edges = Vec::new();
        for i in 0..(n - 1) {
            for j in (i + 1)..n {
                edges.push((i, j));
            }
        }
        return Ok(SimpleGraph { n, edges });
    }

    let log_failure_probability = (1.0 - p).ln();
    let mut edges = Vec::new();
    for left in 0..n {
        let mut right = left + 1;
        while right < n {
            let uniform: f64 = rng.random();
            let skipped = ((1.0 - uniform).ln() / log_failure_probability).floor() as usize;
            right += skipped;
            if right < n {
                edges.push((left, right));
                right += 1;
            }
        }
    }

    Ok(SimpleGraph { n, edges })
}

/// Erdos-Renyi G(n, M) graph, of size `n` with exactly `m` edges.
///
/// Floyd's algorithm samples the edge indices in O(M) time.
pub fn erdos_renyi_gnm<R: Rng + ?Sized>(
    n: usize,
    m: usize,
    rng: &mut R,
) -> Result<SimpleGraph, IxaError> {
    let max_edges = n.saturating_mul(n.saturating_sub(1)) / 2;
    if m > max_edges {
        return Err(IxaError::InvalidSimpleGraph {
            message: format!("{m} exceeds maximum number of edges {max_edges}"),
        });
    }

    if m == 0 {
        return Ok(SimpleGraph { n, edges: vec![] });
    }

    let mut selected: HashSet<usize> = HashSet::new();
    for i in (max_edges - m)..max_edges {
        let candidate = rng.random_range(0..=i);
        if !selected.insert(candidate) {
            selected.insert(i);
        }
    }

    let mut indices: Vec<_> = selected.into_iter().collect();
    indices.sort_unstable();
    let edges = indices
        .into_iter()
        .map(|index| edge_from_index(n, index))
        .collect();

    Ok(SimpleGraph { n, edges })
}

/// Watts-Strogatz graph with `n` vertices, degree `k`, and rewiring
/// probability `p`.
pub fn watts_strogatz<R: Rng + ?Sized>(
    n: usize,
    k: usize,
    p: f64,
    rng: &mut R,
) -> Result<SimpleGraph, IxaError> {
    validate_probability(p)?;
    if n == 0 {
        return Err(IxaError::InvalidSimpleGraph {
            message: "n must be positive".into(),
        });
    };
    if !(k.is_multiple_of(2)) {
        return Err(IxaError::InvalidSimpleGraph {
            message: "k must be even".into(),
        });
    };
    if k >= n {
        return Err(IxaError::InvalidSimpleGraph {
            message: "k must be less than n".into(),
        });
    }

    let half_degree = k / 2;
    let mut edges = Vec::with_capacity(n * half_degree);
    let mut adjacency = vec![HashSet::new(); n];
    for left in 0..n {
        for distance in 1..=half_degree {
            let right = (left + distance) % n;
            edges.push((left, right));
            adjacency[left].insert(right);
            adjacency[right].insert(left);
        }
    }
    if p == 0.0 {
        return Ok(SimpleGraph { n, edges });
    }

    for edge in &mut edges {
        if !rng.random_bool(p) {
            continue;
        }
        let (kept, old_rewired) = *edge;
        if adjacency[kept].len() == n - 1 {
            continue;
        }
        let new_rewired = loop {
            let candidate = rng.random_range(0..n);
            if candidate != kept && !adjacency[kept].contains(&candidate) {
                break candidate;
            }
        };
        adjacency[kept].remove(&old_rewired);
        adjacency[old_rewired].remove(&kept);
        adjacency[kept].insert(new_rewired);
        adjacency[new_rewired].insert(kept);
        *edge = (kept, new_rewired);
    }

    Ok(SimpleGraph { n, edges })
}

/// Barabasi-Albert graph with an initial `m0`-vertex clique.
///
/// Each new vertex emits `m` preferential-attachment edges to distinct older
/// vertices in O(n * m) expected time using a stub list. The initial clique
/// must therefore contain at least `m` vertices.
pub fn barabasi_albert<R: Rng + ?Sized>(
    n: usize,
    m: usize,
    m0: usize,
    rng: &mut R,
) -> Result<SimpleGraph, IxaError> {
    if !(0 < m && m <= m0 && m0 <= n) {
        return Err(IxaError::InvalidSimpleGraph {
            message: "requires 0 < m <= m0 <= n".into(),
        });
    }

    let total_edges = m0 * (m0 - 1) / 2 + (n - m0) * m;
    let mut edges = Vec::with_capacity(total_edges);
    let mut stubs = Vec::with_capacity(total_edges * 2);

    for left in 0..m0 {
        for right in (left + 1)..m0 {
            edges.push((left, right));
            stubs.push(left);
            stubs.push(right);
        }
    }

    let mut targets = Vec::with_capacity(m);

    for new_vertex in m0..n {
        targets.clear();
        if new_vertex == m {
            targets.extend(0..m);
        } else {
            while targets.len() < m {
                let candidate = stubs[rng.random_range(0..stubs.len())];
                if !targets.contains(&candidate) {
                    targets.push(candidate);
                }
            }
        }
        for &target in &targets {
            edges.push((new_vertex, target));
            stubs.push(new_vertex);
            stubs.push(target);
        }
    }

    Ok(SimpleGraph { n, edges })
}

// Erdos-Renyi G(n, M) support function
fn edge_from_index(n: usize, index: usize) -> (usize, usize) {
    let mut low = 0;
    let mut high = n - 2;
    while low <= high {
        let left = low + (high - low) / 2;
        let row_start = left * (2 * n - left - 1) / 2;
        let next_row_start = (left + 1) * (2 * n - left - 2) / 2;
        if index < row_start {
            high = left - 1;
        } else if index >= next_row_start {
            low = left + 1;
        } else {
            return (left, left + 1 + index - row_start);
        }
    }
    unreachable!("edge index must identify an edge")
}

#[cfg(test)]
mod tests {
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::*;

    fn rng(seed: u64) -> impl Rng {
        StdRng::seed_from_u64(seed)
    }

    #[test]
    fn gnp_probability_zero() {
        for n in [0_usize, 1, 8] {
            let graph = erdos_renyi_gnp(n, 0.0, &mut rng(7)).unwrap();
            assert!(graph.edges.is_empty());
        }
    }

    #[test]
    fn gnp_probability_one() {
        let seed = 7;
        for n in [0, 1] {
            let graph = erdos_renyi_gnp(n, 1.0, &mut rng(seed)).unwrap();
            assert!(graph.edges.is_empty());
        }
        for n in [2, 5, 10] {
            let graph = erdos_renyi_gnp(n, 1.0, &mut rng(seed)).unwrap();
            assert_eq!(graph.edges.len(), n * (n - 1) / 2);
        }
    }

    #[test]
    fn gnp_is_reproducible() {
        for seed in 0..10 {
            let gnp1 = erdos_renyi_gnp(30, 0.2, &mut rng(seed)).unwrap();
            let gnp2 = erdos_renyi_gnp(30, 0.2, &mut rng(seed)).unwrap();
            assert_eq!(gnp1, gnp2);
        }
    }

    #[test]
    fn gnp_generates_edges_with_requested_probability() {
        const RUNS: usize = 1_000;
        const N: usize = 5;
        const PROBABILITIES: [f64; 2] = [0.2, 0.8];
        // Over RUNS trials, the number of times a particular edge appears is
        // Binomial(RUNS, p). Therefore, its observed proportion has standard
        // error sqrt(p * (1 - p) / RUNS). We test N * (N - 1) comparisons for
        // each p, so the Bonferroni-adjusted two-sided 95% z score is
        // z_(1 - 0.05 / (2 * N * (N - 1))) ~= 3.02.
        const Z_SCORE: f64 = 3.02;

        for probability in PROBABILITIES {
            let mut edge_counts = [[0_usize; N]; N];
            let mut random = rng(0);

            for _ in 0..RUNS {
                let graph = erdos_renyi_gnp(N, probability, &mut random).unwrap();
                for &(left, right) in graph.edges() {
                    edge_counts[left][right] += 1;
                }
            }

            for (left, counts) in edge_counts.iter().enumerate() {
                for (right, &count) in counts.iter().enumerate().skip(left + 1) {
                    let observed_probability = count as f64 / RUNS as f64;
                    // The tolerance is the adjusted z score multiplied by
                    // the standard error of the observed edge probability.
                    let standard_error = (probability * (1.0 - probability) / RUNS as f64).sqrt();
                    let tolerance = Z_SCORE * standard_error;
                    assert!(
                        (observed_probability - probability).abs() <= tolerance,
                        "edge ({left}, {right}) appeared with probability {observed_probability:.4}, expected {probability}"
                    );
                }
            }
        }
    }

    #[test]
    fn gnp_generates_expected_edge_count() {
        const RUNS: usize = 1_000;
        const N: usize = 10;
        const PROBABILITIES: [f64; 2] = [0.2, 0.8];
        const BONFERRONI_Z_SCORE: f64 = 2.24;
        const VARIANCE_RELATIVE_TOLERANCE: f64 = 0.03;

        for probability in PROBABILITIES {
            let mut random = rng(0);

            // There are K = N * (N - 1) / 2 possible undirected edges. Since
            // each edge is present independently with probability p, the
            // total edge count is Binomial(K, p), giving E[E] = K * p and
            // Var(E) = K * p * (1 - p).
            let possible_edges = (N * (N - 1) / 2) as f64;
            let expected_edges = possible_edges * probability;
            let expected_edge_variance = possible_edges * probability * (1.0 - probability);

            let edge_counts: Vec<_> = (0..RUNS)
                .map(|_| {
                    erdos_renyi_gnp(N, probability, &mut random)
                        .unwrap()
                        .edges()
                        .len() as f64
                })
                .collect();

            let observed_average = edge_counts.iter().sum::<f64>() / RUNS as f64;
            // The average of RUNS independent edge counts has standard error
            // sqrt(Var(E) / RUNS). We test the two probabilities p and 1 - p,
            // so Bonferroni correction gives z_(1 - 0.05 / (2 * 2)) ~= 2.24.
            // Thus tolerance = 2.24 * sqrt(K * p * (1 - p) / RUNS).
            let tolerance = BONFERRONI_Z_SCORE
                * (possible_edges * probability * (1.0 - probability) / RUNS as f64).sqrt();
            assert!(
                (observed_average - expected_edges).abs() <= tolerance,
                "for probability {probability}, observed average edge count {observed_average:.4}, expected {expected_edges}"
            );
            let observed_variance = edge_counts
                .iter()
                .map(|&count| (count - observed_average).powi(2))
                .sum::<f64>()
                / (RUNS - 1) as f64;
            assert!(
                (observed_variance - expected_edge_variance).abs()
                    <= VARIANCE_RELATIVE_TOLERANCE * expected_edge_variance,
                "for probability {probability}, observed edge count variance {observed_variance:.4}, expected {expected_edge_variance}"
            );
        }
    }

    #[test]
    fn gnm_generates_exact_edge_counts() {
        for n in [0_usize, 1, 8] {
            let possible_edges = n * n.saturating_sub(1) / 2;
            for m in [0, 1.min(possible_edges), possible_edges / 2, possible_edges] {
                let graph = erdos_renyi_gnm(n, m, &mut rng(7)).unwrap();
                assert_eq!(graph.n, n);
                assert_eq!(graph.edges.len(), m);
                assert!(graph.edges.iter().all(|&(left, right)| left < right));
                let unique: HashSet<_> = graph.edges.iter().copied().collect();
                assert_eq!(unique.len(), m);
            }
        }
    }

    #[test]
    fn gnm_is_reproducible() {
        for seed in 0..10 {
            assert_eq!(
                erdos_renyi_gnm(30, 20, &mut rng(seed)).unwrap(),
                erdos_renyi_gnm(30, 20, &mut rng(seed)).unwrap()
            );
        }
    }

    #[test]
    fn watts_strogatz_preserves_edge_count_and_reproducibility() {
        for seed in 0..10 {
            let graph = watts_strogatz(30, 4, 0.2, &mut rng(seed)).unwrap();
            assert_eq!(graph.edges.len(), 30 * 4 / 2);
            assert_eq!(graph, watts_strogatz(30, 4, 0.2, &mut rng(seed)).unwrap());
            assert!(graph.edges.iter().all(|&(left, right)| left != right));
            assert_eq!(
                graph.edges.iter().collect::<HashSet<_>>().len(),
                graph.edges.len()
            );
        }
    }

    #[test]
    fn barabasi_albert_has_expected_edge_count_and_is_reproducible() {
        for seed in 0..10 {
            let graph = barabasi_albert(30, 3, 3, &mut rng(seed)).unwrap();
            assert_eq!(graph.edges.len(), 3 + 27 * 3);
            assert_eq!(graph, barabasi_albert(30, 3, 3, &mut rng(seed)).unwrap());
            assert!(graph.edges[3..].iter().all(|&(left, right)| left > right));
        }
    }

    #[test]
    fn barabasi_albert_supports_an_initial_clique() {
        let graph = barabasi_albert(10, 2, 3, &mut rng(7)).unwrap();
        assert_eq!(graph.edges.len(), 3 + 7 * 2);
        assert!(graph.edges[..3].contains(&(0, 1)));
        assert!(graph.edges[..3].contains(&(0, 2)));
        assert!(graph.edges[..3].contains(&(1, 2)));
    }

    #[test]
    fn barabasi_albert_rejects_m_greater_than_m0() {
        assert!(barabasi_albert(10, 3, 1, &mut rng(7)).is_err());
    }
}
