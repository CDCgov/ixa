/*!

[`DegreeDistribution`] summarizes the degree counts of a network layer and computes
moments, variance, skewness, kurtosis, and excess degree from those counts.

*/

/// Any integer degree >= 2 overflows `f64` at exponent 1024, while degree 1 stays `1.0`.
const MAX_FINITE_DEGREE_EXPONENT: u32 = 1024;

/// The out-degree distribution of a network layer (degree distribution on an undirected
/// network).
///
/// `counts()[d]` is the number of entities with degree `d`, with trailing zeros trimmed
/// so `counts().last()` is never `Some(&0)`. An empty distribution (no entities) has
/// empty `counts()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DegreeDistribution {
    counts: Vec<usize>,
    entity_count: usize,
    degree_sum: usize,
}

impl DegreeDistribution {
    pub(super) fn empty() -> Self {
        Self {
            counts: Vec::new(),
            entity_count: 0,
            degree_sum: 0,
        }
    }

    pub(super) fn from_parts(counts: Vec<usize>, entity_count: usize, degree_sum: usize) -> Self {
        debug_assert_ne!(counts.last(), Some(&0));
        debug_assert_eq!(counts.iter().sum::<usize>(), entity_count);
        debug_assert_eq!(
            counts
                .iter()
                .enumerate()
                .map(|(degree, &count)| degree * count)
                .sum::<usize>(),
            degree_sum
        );
        Self {
            counts,
            entity_count,
            degree_sum,
        }
    }

    /// Builds a degree distribution from per-degree entity counts, trimming trailing zeros.
    ///
    /// # Panics
    /// Panics if the total entity count or total degree sum overflows `usize`.
    #[must_use]
    pub fn from_counts(mut counts: Vec<usize>) -> Self {
        while counts.last() == Some(&0) {
            counts.pop();
        }
        let mut entity_count = 0usize;
        let mut degree_sum = 0usize;
        for (degree, &count) in counts.iter().enumerate() {
            entity_count = entity_count
                .checked_add(count)
                .expect("degree distribution entity count overflowed usize");
            let weighted = degree
                .checked_mul(count)
                .expect("degree distribution degree sum overflowed usize");
            degree_sum = degree_sum
                .checked_add(weighted)
                .expect("degree distribution degree sum overflowed usize");
        }
        Self {
            counts,
            entity_count,
            degree_sum,
        }
    }

    /// Entity counts indexed by degree (`counts()[d]` is the number of entities with
    /// degree `d`), with trailing zeros trimmed. Empty when there are no entities.
    #[must_use]
    pub fn counts(&self) -> &[usize] {
        &self.counts
    }

    /// The number of entities with exactly `degree` outgoing edges.
    #[must_use]
    pub fn count(&self, degree: usize) -> usize {
        self.counts.get(degree).copied().unwrap_or(0)
    }

    /// The total number of entities in this distribution.
    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.entity_count
    }

    /// Whether this distribution covers zero entities.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entity_count == 0
    }

    /// The highest degree present in this distribution, or `None` when empty.
    #[must_use]
    pub fn max_degree(&self) -> Option<usize> {
        self.counts.len().checked_sub(1)
    }

    /// Returns a copy of this distribution excluding degree-0 entities (entities with no
    /// outgoing edges).
    #[must_use]
    pub fn without_isolates(&self) -> Self {
        let isolates = self.count(0);
        if isolates == 0 {
            return self.clone();
        }
        let entity_count = self.entity_count - isolates;
        if entity_count == 0 {
            return Self::empty();
        }
        let mut counts = self.counts.clone();
        counts[0] = 0;
        Self {
            counts,
            entity_count,
            degree_sum: self.degree_sum,
        }
    }

    /// The mean degree (first raw moment), or `None` when empty.
    #[must_use]
    pub fn mean(&self) -> Option<f64> {
        if self.entity_count == 0 {
            return None;
        }
        Some(self.degree_sum as f64 / self.entity_count as f64)
    }

    /// The `order`-th raw moment (mean of `degree^order`), or `None` when empty.
    #[must_use]
    pub fn moment(&self, order: u32) -> Option<f64> {
        if self.entity_count == 0 {
            return None;
        }
        let entity_count = self.entity_count as f64;
        let sum = match order {
            0 => return Some(1.0),
            1 => return self.mean(),
            2 => self.positive_degree_sum(|degree| degree * degree),
            3 => self.positive_degree_sum(|degree| degree * degree * degree),
            4 => self.positive_degree_sum(|degree| {
                let squared = degree * degree;
                squared * squared
            }),
            _ => {
                let exponent = order.min(MAX_FINITE_DEGREE_EXPONENT) as i32;
                self.positive_degree_sum(|degree| degree.powi(exponent))
            }
        };
        Some(sum / entity_count)
    }

    /// The population variance (dividing by [`entity_count`](Self::entity_count), not one
    /// less), or `None` when empty.
    #[must_use]
    pub fn variance(&self) -> Option<f64> {
        let mean = self.mean()?;
        let mut distinct_degrees = 0usize;
        let mut squared_diff_sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate() {
            if count == 0 {
                continue;
            }
            distinct_degrees += 1;
            let diff = degree as f64 - mean;
            squared_diff_sum += count as f64 * (diff * diff);
        }
        if distinct_degrees <= 1 {
            return Some(0.0);
        }
        Some(squared_diff_sum / self.entity_count as f64)
    }

    /// The skewness (third standardized moment), or `None` when empty or when all
    /// entities have the same degree (zero variance).
    #[must_use]
    pub fn skewness(&self) -> Option<f64> {
        let mean = self.mean()?;
        let mut distinct_degrees = 0usize;
        let mut second_sum = 0.0;
        let mut third_sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate() {
            if count == 0 {
                continue;
            }
            distinct_degrees += 1;
            let count_f = count as f64;
            let diff = degree as f64 - mean;
            let diff_squared = diff * diff;
            second_sum += count_f * diff_squared;
            third_sum += count_f * diff_squared * diff;
        }
        if distinct_degrees <= 1 || second_sum == 0.0 {
            return None;
        }
        let entity_count = self.entity_count as f64;
        let variance = second_sum / entity_count;
        Some((third_sum / entity_count) / (variance * variance.sqrt()))
    }

    /// The kurtosis (fourth standardized moment, `3.0` for a normal distribution; subtract
    /// 3 for excess kurtosis), or `None` when empty or when all entities have the same
    /// degree (zero variance).
    #[must_use]
    pub fn kurtosis(&self) -> Option<f64> {
        let mean = self.mean()?;
        let mut distinct_degrees = 0usize;
        let mut second_sum = 0.0;
        let mut fourth_sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate() {
            if count == 0 {
                continue;
            }
            distinct_degrees += 1;
            let count_f = count as f64;
            let diff = degree as f64 - mean;
            let diff_squared = diff * diff;
            second_sum += count_f * diff_squared;
            fourth_sum += count_f * diff_squared * diff_squared;
        }
        if distinct_degrees <= 1 || second_sum == 0.0 {
            return None;
        }
        let entity_count = self.entity_count as f64;
        let variance = second_sum / entity_count;
        Some((fourth_sum / entity_count) / (variance * variance))
    }

    /// The mean excess degree `(E[d^2] - E[d]) / E[d]`, or `None` when there are no edges.
    ///
    /// On an undirected (or symmetric bidirectional) network, this is the expected number
    /// of other edges on the neighbor reached by following a uniformly random edge. It is
    /// unaffected by degree-0 entities.
    #[must_use]
    pub fn excess_degree(&self) -> Option<f64> {
        if self.degree_sum == 0 {
            return None;
        }
        let mut excess_sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate().skip(2) {
            if count == 0 {
                continue;
            }
            let degree_f = degree as f64;
            excess_sum += count as f64 * degree_f * (degree_f - 1.0);
        }
        Some(excess_sum / self.degree_sum as f64)
    }

    fn positive_degree_sum(&self, term: impl Fn(f64) -> f64) -> f64 {
        let mut sum = 0.0;
        for (degree, &count) in self.counts.iter().enumerate().skip(1) {
            if count == 0 {
                continue;
            }
            sum += count as f64 * term(degree as f64);
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::DegreeDistribution;

    fn assert_close(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("expected Some(f64)");
        let tolerance = 1e-12_f64.max(expected.abs() * 1e-12);
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} != {expected}"
        );
    }

    #[test]
    fn empty_distribution_returns_none_for_moments() {
        let dist = DegreeDistribution::from_counts(vec![]);
        assert!(dist.is_empty());
        assert_eq!(dist.entity_count(), 0);
        assert!(dist.counts().is_empty());
        assert_eq!(dist.count(0), 0);
        assert_eq!(dist.max_degree(), None);
        assert_eq!(dist.mean(), None);
        for order in [0, 1, 2, 3, 4, u32::MAX] {
            assert_eq!(dist.moment(order), None);
        }
        assert_eq!(dist.variance(), None);
        assert_eq!(dist.skewness(), None);
        assert_eq!(dist.kurtosis(), None);
        assert_eq!(dist.excess_degree(), None);
        assert_eq!(dist.without_isolates(), dist);
    }

    #[test]
    fn all_isolates_distribution() {
        let dist = DegreeDistribution::from_counts(vec![5, 0, 0]);
        assert!(!dist.is_empty());
        assert_eq!(dist.entity_count(), 5);
        assert_eq!(dist.counts(), &[5]);
        assert_eq!(dist.count(0), 5);
        assert_eq!(dist.count(1), 0);
        assert_eq!(dist.max_degree(), Some(0));
        assert_eq!(dist.mean(), Some(0.0));
        assert_eq!(dist.moment(0), Some(1.0));
        assert_eq!(dist.moment(1), Some(0.0));
        assert_eq!(dist.moment(2), Some(0.0));
        assert_eq!(dist.moment(u32::MAX), Some(0.0));
        assert_eq!(dist.variance(), Some(0.0));
        assert_eq!(dist.skewness(), None);
        assert_eq!(dist.kurtosis(), None);
        assert_eq!(dist.excess_degree(), None);

        let active = dist.without_isolates();
        assert!(active.is_empty());
        assert!(active.counts().is_empty());
        assert_eq!(active.mean(), None);
    }

    #[test]
    fn constant_positive_degree_has_zero_variance_and_undefined_shape() {
        let dist = DegreeDistribution::from_counts(vec![0, 4]);
        assert_eq!(dist.mean(), Some(1.0));
        assert_eq!(dist.moment(0), Some(1.0));
        assert_eq!(dist.moment(2), Some(1.0));
        assert_eq!(dist.moment(u32::MAX), Some(1.0));
        assert_eq!(dist.variance(), Some(0.0));
        assert_eq!(dist.skewness(), None);
        assert_eq!(dist.kurtosis(), None);
        assert_eq!(dist.excess_degree(), Some(0.0));
        assert_eq!(dist.without_isolates(), dist);
    }

    #[test]
    fn star_with_isolates_and_without_isolates() {
        // Degrees: 0, 0, 1, 1, 1, 3 (6 entities, 4 connected).
        let dist = DegreeDistribution::from_counts(vec![2, 3, 0, 1]);
        assert_eq!(dist.entity_count(), 6);
        assert_eq!(dist.max_degree(), Some(3));
        assert_close(dist.mean(), 1.0);
        assert_close(dist.moment(0), 1.0);
        assert_close(dist.moment(1), 1.0);
        assert_close(dist.moment(2), 2.0);
        assert_close(dist.moment(3), 5.0);
        assert_close(dist.moment(4), 14.0);
        assert_close(dist.variance(), 1.0);
        // Deviations from mean=1: -1 (x2), 0 (x3), +2 (x1).
        // m3 = (-2 + 8)/6 = 1.0, m4 = (2 + 16)/6 = 3.0.
        assert_close(dist.skewness(), 1.0);
        assert_close(dist.kurtosis(), 3.0);
        assert_close(dist.excess_degree(), 1.0);

        // Zero-count gap at degree 2 must not produce NaN for huge order.
        assert_eq!(dist.moment(u32::MAX), Some(f64::INFINITY));

        let active = dist.without_isolates();
        assert_eq!(active.counts(), &[0, 3, 0, 1]);
        assert_eq!(active.entity_count(), 4);
        assert_close(active.mean(), 1.5);
        assert_close(active.moment(2), 3.0);
        assert_close(active.moment(3), 7.5);
        assert_close(active.variance(), 0.75);
        assert_close(active.skewness(), 2.0 / 3.0_f64.sqrt());
        assert_close(active.kurtosis(), 7.0 / 3.0);
        assert_close(active.excess_degree(), 1.0);
        assert_eq!(active.without_isolates(), active);
    }
}
