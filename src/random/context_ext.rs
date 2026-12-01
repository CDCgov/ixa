use std::cell::RefMut;
use std::hash::Hasher;

use log::trace;

use crate::hashing::DeterministicHasher;
use crate::rand::distr::uniform::{SampleRange, SampleUniform, Uniform};
use crate::rand::distr::weighted::Weight;
use crate::rand::distr::Distribution;
use crate::rand::{Rng, RngExt};
use crate::random::{RngPlugin, RngSlotPlugin};
use crate::{Context, ContextBase, RngId};

/// Gets a mutable reference to the random number generator associated with the given
/// [`RngId`]. The RNG is created lazily: the first time a given [`RngId`] is used, its
/// generator is initialized from the current base seed. The base seed is `0` unless it
/// has been set with [`ContextRandomExt::init_random`].
///
/// Panics if this RNG is already borrowed by an active sampler callback.
#[inline]
fn get_rng<R: RngId>(context: &impl ContextBase) -> RefMut<'_, R::RngType> {
    context
        .get_data(RngSlotPlugin::<R>::KEY)
        .try_borrow_mut()
        .expect("RNG state is already borrowed; sampler callbacks must not recursively sample")
}

// This is a trait extension on Context for
// random number generation functionality.
pub trait ContextRandomExt: ContextBase {
    /// Initializes the `RngPlugin` data container to store the base seed and clears
    /// any existing RNGs so they are re-seeded lazily on next use.
    fn init_random(&mut self, base_seed: u64) {
        trace!("initializing random module");
        self.get_data_mut(RngPlugin).base_seed = base_seed;
        self.reset_rngs();
    }

    /// Gets a random sample from the random number generator associated with the given
    /// [`RngId`] by applying the specified sampler function. The RNG is created lazily from
    /// the current base seed on first use. The base seed is `0` unless it has been set with
    /// [`ContextRandomExt::init_random`].
    ///
    /// # Panics
    ///
    /// Panics if RNG state is already borrowed, such as when a sampler callback
    /// recursively samples from the same context.
    #[must_use]
    fn sample<R: RngId + 'static, T>(
        &self,
        _rng_type: R,
        sampler: impl FnOnce(&mut R::RngType) -> T,
    ) -> T {
        let mut rng = get_rng::<R>(self);
        sampler(&mut rng)
    }

    /// Returns a deterministic debug fingerprint for the current position of the random number
    /// generator associated with the given [`RngId`].
    ///
    /// This clones the current generator and hashes a small number of draws from the clone, so it
    /// does not advance the generator used by sampling. The returned value is intended only for
    /// comparing checkpoints across runs of the same code and dependency versions. It is not a
    /// serialization format, and it does not guarantee reproducibility across RNG algorithm or
    /// version changes.
    #[must_use]
    fn debug_rng_state<R: RngId + 'static>(&self, _rng_id: R) -> u64
    where
        R::RngType: Clone + Rng,
    {
        let rng = get_rng::<R>(self);
        let mut rng_snapshot = (*rng).clone();
        let mut hasher = DeterministicHasher::default();

        for _ in 0..4 {
            hasher.write(&rng_snapshot.next_u64().to_le_bytes());
        }

        hasher.finish()
    }

    /// Gets a random sample from the specified distribution using a random number generator
    /// associated with the given [`RngId`]. The RNG is created lazily from the current base seed
    /// on first use. The base seed is `0` unless it has been set with
    /// [`ContextRandomExt::init_random`].
    ///
    /// # Panics
    ///
    /// Panics if RNG state is already borrowed by an active sampler callback.
    #[must_use]
    fn sample_distr<R: RngId + 'static, T>(
        &self,
        _rng_type: R,
        distribution: impl Distribution<T>,
    ) -> T
    where
        R::RngType: Rng,
    {
        let mut rng = get_rng::<R>(self);
        distribution.sample::<R::RngType>(&mut rng)
    }

    /// Gets a random sample within the range provided by `range`
    /// using the generator associated with the given [`RngId`].
    ///
    /// # Panics
    ///
    /// Panics if RNG state is already borrowed or if `range` is invalid for the
    /// sampled type.
    #[must_use]
    fn sample_range<R: RngId + 'static, S, T>(&self, rng_id: R, range: S) -> T
    where
        R::RngType: Rng,
        S: SampleRange<T>,
        T: SampleUniform,
    {
        self.sample(rng_id, |rng| rng.random_range(range))
    }

    /// Gets a random boolean value which is true with probability `p` using the
    /// generator associated with the given [`RngId`]. The supplied probability
    /// is converted to `f64` before sampling.
    ///
    /// ```
    /// use ixa::{define_rng, Context, ContextRandomExt};
    ///
    /// define_rng!(ExampleRng);
    ///
    /// struct Probability(f64);
    ///
    /// impl From<Probability> for f64 {
    ///     fn from(probability: Probability) -> Self {
    ///         probability.0
    ///     }
    /// }
    ///
    /// let mut context = Context::new();
    /// context.init_random(42);
    /// assert!(context.sample_bool(ExampleRng, Probability(1.0)));
    /// ```
    ///
    /// # Panics
    ///
    /// Panics if RNG state is already borrowed or if the provided probability `p`
    /// is not in the interval `0.0..=1.0`.
    #[must_use]
    fn sample_bool<R: RngId + 'static>(&self, rng_id: R, p: impl Into<f64>) -> bool
    where
        R::RngType: Rng,
    {
        let p = p.into();
        self.sample(rng_id, |rng| rng.random_bool(p))
    }

    /// Draws a random entry out of the list provided in `weights`
    /// with the given weights using the generator associated with the
    /// given [`RngId`]. The weights must be nonnegative numbers with at
    /// least one positive weight.
    ///
    /// # Panics
    ///
    /// Panics if RNG state is already borrowed or if `weights` is not a list
    /// of nonnegative numbers with at least one positive weight.
    #[must_use]
    fn sample_weighted<R: RngId + 'static, T>(&self, _rng_id: R, weights: &[T]) -> usize
    where
        R::RngType: Rng,
        T: Clone
            + Default
            + SampleUniform
            + for<'a> std::ops::AddAssign<&'a T>
            + PartialOrd
            + Weight,
    {
        const INVALID_WEIGHTS_MSG: &str =
            "weights must be nonnegative numbers with at least one positive weight";

        let zero = T::ZERO;
        let mut total_weight = zero.clone();
        for weight in weights {
            assert!(*weight >= zero, "{INVALID_WEIGHTS_MSG}");
            if total_weight.checked_add_assign(weight).is_err() {
                panic!("{INVALID_WEIGHTS_MSG}");
            }
        }

        // An empty or all-zero list has a total of zero, which is an empty range.
        let Ok(distribution) = Uniform::new(zero.clone(), total_weight) else {
            panic!("{INVALID_WEIGHTS_MSG}");
        };
        let chosen_weight = {
            let mut rng = get_rng::<R>(self);
            distribution.sample(&mut *rng)
        };

        let mut cumulative = zero;
        for (index, weight) in weights.iter().enumerate() {
            cumulative += weight;
            if chosen_weight < cumulative {
                return index;
            }
        }
        unreachable!("the sampled weight is below the total weight")
    }
}

impl ContextRandomExt for Context {}

impl Context {
    /// Drops every RNG created so far, so each is seeded again on its next use.
    pub(crate) fn reset_rngs(&mut self) {
        let rng_indices = std::mem::take(self.get_data_mut(RngPlugin).initialized_rngs.get_mut());
        for index in rng_indices {
            self.reset_data_plugin_by_index(index);
        }
    }
}

#[cfg(test)]
mod test {
    use crate::context::Context;
    use crate::rand::distr::weighted::WeightedIndex;
    use crate::rand::distr::Distribution;
    use crate::rand::Rng;
    use crate::random::context_ext::ContextRandomExt;
    use crate::{define_data_plugin, define_rng};

    define_rng!(FooRng);
    define_rng!(BarRng);

    struct Probability(f64);

    impl From<Probability> for f64 {
        fn from(probability: Probability) -> Self {
            probability.0
        }
    }

    #[test]
    fn get_rng_basic() {
        let mut context = Context::new();
        context.init_random(42);

        assert_ne!(
            context.sample(FooRng, Rng::next_u64),
            context.sample(FooRng, Rng::next_u64)
        );
    }

    #[test]
    fn multiple_rng_types() {
        let mut context = Context::new();
        context.init_random(42);

        assert_ne!(
            context.sample(FooRng, Rng::next_u64),
            context.sample(BarRng, Rng::next_u64)
        );
    }

    #[test]
    fn reset_seed() {
        let mut context = Context::new();
        context.init_random(42);

        let run_0 = context.sample(FooRng, Rng::next_u64);
        let run_1 = context.sample(FooRng, Rng::next_u64);

        // Reset with same seed, ensure we get the same values
        context.init_random(42);
        assert_eq!(run_0, context.sample(FooRng, Rng::next_u64));
        assert_eq!(run_1, context.sample(FooRng, Rng::next_u64));

        // Reset with different seed, ensure we get different values
        context.init_random(88);
        assert_ne!(run_0, context.sample(FooRng, Rng::next_u64));
        assert_ne!(run_1, context.sample(FooRng, Rng::next_u64));
    }

    #[test]
    fn debug_rng_state_matches_for_same_seed_and_progress() {
        let mut context_0 = Context::new();
        context_0.init_random(42);
        let mut context_1 = Context::new();
        context_1.init_random(42);

        for _ in 0..3 {
            let _ = context_0.sample(FooRng, Rng::next_u64);
            let _ = context_1.sample(FooRng, Rng::next_u64);
        }

        assert_eq!(
            context_0.debug_rng_state(FooRng),
            context_1.debug_rng_state(FooRng)
        );
    }

    #[test]
    fn debug_rng_state_changes_with_rng_progress() {
        let mut context = Context::new();
        context.init_random(42);

        let initial = context.debug_rng_state(FooRng);
        let _ = context.sample(FooRng, Rng::next_u64);

        assert_ne!(initial, context.debug_rng_state(FooRng));
    }

    #[test]
    fn debug_rng_state_is_stable_without_sampling() {
        let mut context = Context::new();
        context.init_random(42);

        assert_eq!(
            context.debug_rng_state(FooRng),
            context.debug_rng_state(FooRng)
        );
    }

    #[test]
    fn debug_rng_state_does_not_affect_next_sample() {
        let mut with_debug = Context::new();
        with_debug.init_random(42);
        let mut without_debug = Context::new();
        without_debug.init_random(42);

        let _ = with_debug.debug_rng_state(FooRng);

        assert_eq!(
            with_debug.sample(FooRng, Rng::next_u64),
            without_debug.sample(FooRng, Rng::next_u64)
        );
    }

    #[test]
    fn debug_rng_state_resets_with_seed() {
        let mut context = Context::new();
        context.init_random(42);

        let initial = context.debug_rng_state(FooRng);
        let _ = context.sample(FooRng, Rng::next_u64);
        assert_ne!(initial, context.debug_rng_state(FooRng));

        context.init_random(42);
        assert_eq!(initial, context.debug_rng_state(FooRng));
    }

    #[test]
    fn debug_rng_state_is_independent_by_rng_id() {
        let mut context_0 = Context::new();
        context_0.init_random(42);
        let mut context_1 = Context::new();
        context_1.init_random(42);

        let foo_initial = context_0.debug_rng_state(FooRng);
        let bar_initial = context_0.debug_rng_state(BarRng);
        assert_ne!(foo_initial, bar_initial);

        let _ = context_0.sample(FooRng, Rng::next_u64);
        let _ = context_1.sample(BarRng, Rng::next_u64);

        assert_ne!(context_0.debug_rng_state(FooRng), foo_initial);
        assert_eq!(context_0.debug_rng_state(BarRng), bar_initial);
        assert_eq!(context_1.debug_rng_state(FooRng), foo_initial);
        assert_ne!(context_1.debug_rng_state(BarRng), bar_initial);
    }

    define_data_plugin!(
        SamplerData,
        WeightedIndex<f64>,
        WeightedIndex::new(vec![1.0]).unwrap()
    );

    #[test]
    fn sampler_function_closure_capture() {
        let mut context = Context::new();
        context.init_random(42);

        // Initialize weighted sampler. Zero is selected with probability 1/3, one with a
        // probability of 2/3.
        *context.get_data_mut(SamplerData) = WeightedIndex::new(vec![1.0, 2.0]).unwrap();

        let parameters = context.get_data(SamplerData);
        let n_samples = 3000;
        let mut zero_counter = 0;
        for _ in 0..n_samples {
            let sample = context.sample(FooRng, |rng| parameters.sample(rng));
            if sample == 0 {
                zero_counter += 1;
            }
        }
        // The expected value of `zero_counter` is 1000.
        assert!((zero_counter - 1000_i32).abs() < 100);
    }

    #[test]
    fn sample_distribution() {
        let mut context = Context::new();
        context.init_random(42);

        // Initialize weighted sampler. Zero is selected with probability 1/3, one with a
        // probability of 2/3.
        *context.get_data_mut(SamplerData) = WeightedIndex::new(vec![1.0, 2.0]).unwrap();

        let parameters = context.get_data(SamplerData);
        let n_samples = 3000;
        let mut zero_counter = 0;
        for _ in 0..n_samples {
            let sample = context.sample_distr(FooRng, parameters);
            if sample == 0 {
                zero_counter += 1;
            }
        }
        // The expected value of `zero_counter` is 1000.
        assert!((zero_counter - 1000_i32).abs() < 100);
    }

    #[test]
    fn sample_range() {
        let mut context = Context::new();
        context.init_random(42);
        let result = context.sample_range(FooRng, 0..10);
        assert!((0..10).contains(&result));
    }

    #[test]
    fn sample_bool() {
        let mut context = Context::new();
        context.init_random(42);
        let _r: bool = context.sample_bool(FooRng, 0.5);
    }

    #[test]
    fn sample_bool_accepts_into_f64_without_extra_turbofish() {
        let mut context = Context::new();
        context.init_random(42);

        assert!(!context.sample_bool::<FooRng>(FooRng, Probability(0.0)));
        assert!(context.sample_bool::<FooRng>(FooRng, Probability(1.0)));
    }

    #[test]
    #[should_panic(expected = "outside range [0.0, 1.0]")]
    fn sample_bool_rejects_wrapped_invalid_probability() {
        let mut context = Context::new();
        context.init_random(42);

        let _ = context.sample_bool(FooRng, Probability(1.1));
    }

    #[test]
    fn sample_weighted() {
        let mut context = Context::new();
        context.init_random(42);
        let r: usize = context.sample_weighted(FooRng, &[0.1, 0.3, 0.4]);
        assert!(r < 3);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_empty_weights() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[] as &[f64]);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_negative_weight() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[1.0, -1.0]);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_all_zero_weights() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[0.0, 0.0]);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_nan_weight() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[1.0, f64::NAN]);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_infinite_weight() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[1.0, f64::INFINITY]);
    }

    #[test]
    #[should_panic(
        expected = "weights must be nonnegative numbers with at least one positive weight"
    )]
    fn sample_weighted_panics_for_overflowing_integer_weights() {
        let context = Context::new();
        let _ = context.sample_weighted(FooRng, &[u32::MAX, 1]);
    }

    #[test]
    fn sample_weighted_never_selects_zero_weight_entries() {
        let mut context = Context::new();
        context.init_random(42);
        let weights = [0.0, 1.0, 0.0, 2.0, 0.0];
        let mut counts = [0usize; 5];
        for _ in 0..3000 {
            let index = context.sample_weighted(FooRng, &weights);
            counts[index] += 1;
        }
        assert_eq!(counts[0], 0);
        assert_eq!(counts[2], 0);
        assert_eq!(counts[4], 0);
        // Expected: ~1000 for index 1 and ~2000 for index 3.
        assert!((counts[1] as i32 - 1000).abs() < 100);
        assert!((counts[3] as i32 - 2000).abs() < 100);
    }

    #[test]
    fn sample_weighted_matches_weighted_index_for_integers_and_floats() {
        let mut context_two_pass = Context::new();
        context_two_pass.init_random(123);
        let mut context_weighted_index = Context::new();
        context_weighted_index.init_random(123);

        let float_weights = [0.0, 0.1, 0.3, 0.0, 0.6];
        let float_distr = WeightedIndex::new(float_weights).unwrap();
        for _ in 0..200 {
            assert_eq!(
                context_two_pass.sample_weighted(FooRng, &float_weights),
                context_weighted_index.sample_distr(FooRng, &float_distr)
            );
        }

        let int_weights = [0u32, 3, 0, 7, 10];
        let int_distr = WeightedIndex::new(int_weights).unwrap();
        for _ in 0..200 {
            assert_eq!(
                context_two_pass.sample_weighted(BarRng, &int_weights),
                context_weighted_index.sample_distr(BarRng, &int_distr)
            );
        }
    }

    #[test]
    fn reset_seed_resets_multiple_rngs() {
        let mut context = Context::new();
        context.init_random(42);

        let foo_first = context.sample(FooRng, Rng::next_u64);
        let bar_first = context.sample(BarRng, Rng::next_u64);

        context.init_random(42);
        assert_eq!(foo_first, context.sample(FooRng, Rng::next_u64));
        assert_eq!(bar_first, context.sample(BarRng, Rng::next_u64));
    }

    #[test]
    #[should_panic(expected = "RNG state is already borrowed")]
    fn recursive_sample_same_rng_panics() {
        let mut context = Context::new();
        context.init_random(42);
        let _ = context.sample(FooRng, |_| context.sample(FooRng, Rng::next_u64));
    }
}
