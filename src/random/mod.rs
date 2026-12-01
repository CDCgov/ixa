mod context_ext;
mod sampling_algorithms;

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::atomic::AtomicUsize;

pub use context_ext::ContextRandomExt;
use log::trace;
pub use sampling_algorithms::{
    count_and_sample_single_l_reservoir, sample_multiple_from_known_length,
    sample_multiple_l_reservoir, sample_single_excluding, sample_single_excluding_iteration,
    sample_single_excluding_l_reservoir, sample_single_excluding_rejection,
    sample_single_from_known_length, sample_single_l_reservoir,
};

pub use crate::define_rng;
use crate::hashing::hash_str;
use crate::rand::SeedableRng;
use crate::{
    add_data_plugin_to_registry, define_data_plugin, initialize_data_plugin_index, DataPlugin,
    PluginContext,
};

/// Names a random number generator. Do not implement this trait manually; define RNGs
/// with [`define_rng!`](crate::define_rng).
pub trait RngId: Copy + Clone + 'static {
    type RngType: SeedableRng;
    fn get_name() -> &'static str;

    /// The index of this RNG's data plugin in `Context`.
    #[doc(hidden)]
    #[must_use]
    fn id() -> usize;
}

/// Registers `R` by forcing its data plugin index to be assigned. Called from the
/// `ctor` emitted by [`define_rng!`](crate::define_rng).
#[doc(hidden)]
pub fn register_rng<R: RngId>() {
    let _ = R::id();
}

/// Registers the data plugin holding the RNG for `R` and claims its index into
/// `rng_id`, unless another thread already initialized it.
#[doc(hidden)]
#[must_use]
pub fn initialize_rng_id<R: RngId>(rng_id: &AtomicUsize) -> usize {
    add_data_plugin_to_registry::<RngSlotPlugin<R>>();
    initialize_data_plugin_index(rng_id)
}

pub(super) struct RngSeedData {
    pub(super) base_seed: u64,
    pub(super) initialized_rngs: RefCell<Vec<usize>>,
}

// Holds the base seed and the plugin indices of initialized per-RNG slots so
// `init_random` can clear them to re-seed lazily on next use.
define_data_plugin!(
    RngPlugin,
    RngSeedData,
    RngSeedData {
        base_seed: 0,
        initialized_rngs: RefCell::new(Vec::new()),
    }
);

/// Data plugin holding the RNG instance for a single [`RngId`] type `R`.
pub(super) struct RngSlotPlugin<R>(PhantomData<R>);

impl<R> RngSlotPlugin<R> {
    pub(super) const KEY: Self = Self(PhantomData);
}

impl<R: RngId> DataPlugin for RngSlotPlugin<R> {
    type DataContainer = RefCell<R::RngType>;

    fn init<C: PluginContext>(context: &C) -> Self::DataContainer {
        let seed_data = context.get_data(RngPlugin);
        let base_seed = seed_data.base_seed;
        seed_data.initialized_rngs.borrow_mut().push(R::id());
        let seed_offset = hash_str(R::get_name());
        trace!("creating new RNG (seed={base_seed}) for {}", R::get_name());
        RefCell::new(R::RngType::seed_from_u64(
            base_seed.wrapping_add(seed_offset),
        ))
    }

    fn index_within_context() -> usize {
        R::id()
    }
}
