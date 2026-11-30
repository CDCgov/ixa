//! Implementation details for Ixa's plan queues.
//!
//! [`PlanId`] is the only public item in this module. The queues store regular
//! time-ordered plans and shutdown-time plans, sharing a single generational
//! slab and monotonic tie-breaking sequence.

use std::marker::PhantomData;
use std::mem::{align_of, size_of, ManuallyDrop, MaybeUninit};

use crate::context::{Context, ExecutionPhase};
use crate::trace;

type Callback = dyn FnOnce(&mut Context);

const INLINE_CALLBACK_SIZE: usize = 32;
// Read from the storage type, so the inline check cannot drift from it.
const INLINE_CALLBACK_ALIGN: usize = align_of::<InlineCallbackStorage>();
const _: () = assert!(size_of::<InlineCallbackStorage>() == INLINE_CALLBACK_SIZE);

#[repr(C, align(8))]
struct InlineCallbackStorage([MaybeUninit<u8>; INLINE_CALLBACK_SIZE]);

struct SmallCallbackVTable {
    call: unsafe fn(*mut u8, &mut Context),
    drop: unsafe fn(*mut u8),
}

/// Inline-first `FnOnce(&mut Context)` storage.
///
/// Closures up to 32 bytes with alignment <= 8 bytes are stored inline without
/// heap allocation; larger or more strictly aligned closures spill to `Box<F>`.
pub(crate) struct SmallCallback {
    storage: InlineCallbackStorage,
    vtable: &'static SmallCallbackVTable,
    /// The closure may not be `Send` or `Sync`, so neither is this.
    _closure: PhantomData<Box<Callback>>,
}

impl SmallCallback {
    #[inline]
    pub(crate) fn new<F: FnOnce(&mut Context) + 'static>(callback: F) -> Self {
        let mut storage = InlineCallbackStorage([MaybeUninit::uninit(); INLINE_CALLBACK_SIZE]);
        if size_of::<F>() <= INLINE_CALLBACK_SIZE && align_of::<F>() <= INLINE_CALLBACK_ALIGN {
            // SAFETY: `storage` is `INLINE_CALLBACK_SIZE` bytes wide and
            // `INLINE_CALLBACK_ALIGN` aligned, which the check above shows is
            // enough for `F`.
            unsafe {
                storage.0.as_mut_ptr().cast::<F>().write(callback);
            }
            Self {
                storage,
                vtable: &SmallCallbackVTable {
                    call: Self::call_inline::<F>,
                    drop: Self::drop_inline::<F>,
                },
                _closure: PhantomData,
            }
        } else {
            const {
                assert!(size_of::<Box<F>>() <= INLINE_CALLBACK_SIZE);
                assert!(align_of::<Box<F>>() <= INLINE_CALLBACK_ALIGN);
            }
            // SAFETY: `Box<F>` fits in `storage` with valid alignment.
            unsafe {
                storage
                    .0
                    .as_mut_ptr()
                    .cast::<Box<F>>()
                    .write(Box::new(callback));
            }
            Self {
                storage,
                vtable: &SmallCallbackVTable {
                    call: Self::call_boxed::<F>,
                    drop: Self::drop_boxed::<F>,
                },
                _closure: PhantomData,
            }
        }
    }

    #[inline]
    pub(crate) fn call(self, context: &mut Context) {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this.storage` holds the initialized closure (or `Box<F>`)
        // matching `this.vtable`, and `ManuallyDrop` prevents `Drop` from
        // running after `call` moves the value out.
        unsafe { (this.vtable.call)(this.storage.0.as_mut_ptr().cast::<u8>(), context) }
    }

    unsafe fn call_inline<F: FnOnce(&mut Context) + 'static>(ptr: *mut u8, context: &mut Context) {
        // SAFETY: `ptr` points to an initialized `F` in `InlineCallbackStorage`.
        let callback = unsafe { ptr.cast::<F>().read() };
        callback(context);
    }

    unsafe fn drop_inline<F: FnOnce(&mut Context) + 'static>(ptr: *mut u8) {
        // SAFETY: `ptr` points to an initialized `F` that was never invoked.
        unsafe { ptr.cast::<F>().drop_in_place() };
    }

    unsafe fn call_boxed<F: FnOnce(&mut Context) + 'static>(ptr: *mut u8, context: &mut Context) {
        // SAFETY: `ptr` points to an initialized `Box<F>` in `InlineCallbackStorage`.
        let callback = unsafe { ptr.cast::<Box<F>>().read() };
        (*callback)(context);
    }

    unsafe fn drop_boxed<F: FnOnce(&mut Context) + 'static>(ptr: *mut u8) {
        // SAFETY: `ptr` points to an initialized `Box<F>` that was never invoked.
        unsafe { ptr.cast::<Box<F>>().drop_in_place() };
    }
}

impl Drop for SmallCallback {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self.storage` is still initialized because `call` wraps
        // `self` in `ManuallyDrop`.
        unsafe { (self.vtable.drop)(self.storage.0.as_mut_ptr().cast::<u8>()) }
    }
}

const PASSIVE_FLAG: u32 = 1 << 31;
const GENERATION_MASK: u32 = !PASSIVE_FLAG;
const MAX_SLOT_INDEX: u32 = (1 << 30) - 1;

enum PlanSlot {
    Occupied {
        /// Low 31 bits store the slot generation; high bit stores `is_passive`.
        generation_and_flags: u32,
        sequence: u32,
        callback: SmallCallback,
    },
    Vacant {
        generation: u32,
        next_free: u32,
    },
}

struct PlanSlab {
    slots: Vec<PlanSlot>,
    free_head: u32,
}

impl PlanSlab {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_head: u32::MAX,
        }
    }

    #[inline]
    fn insert(&mut self, callback: SmallCallback, sequence: u32, is_passive: bool) -> PlanId {
        let passive_bit = if is_passive { PASSIVE_FLAG } else { 0 };
        if self.free_head != u32::MAX {
            let index = self.free_head as usize;
            let (generation, next_free) = match self.slots[index] {
                PlanSlot::Vacant {
                    generation,
                    next_free,
                } => (generation, next_free),
                PlanSlot::Occupied { .. } => {
                    unreachable!("Ixa internal error: free list pointed to occupied plan slot")
                }
            };
            self.free_head = next_free;
            self.slots[index] = PlanSlot::Occupied {
                generation_and_flags: generation | passive_bit,
                sequence,
                callback,
            };
            PlanId::from_parts(index as u32, generation)
        } else {
            assert!(
                self.slots.len() <= MAX_SLOT_INDEX as usize,
                "Ixa cannot hold more than 2^30 scheduled plans at once"
            );
            let index = self.slots.len() as u32;
            self.slots.push(PlanSlot::Occupied {
                generation_and_flags: passive_bit,
                sequence,
                callback,
            });
            PlanId::from_parts(index, 0)
        }
    }

    #[inline]
    fn contains_schedule(&self, slot_index: u32, expected_sequence: u32) -> bool {
        matches!(
            self.slots.get(slot_index as usize),
            Some(PlanSlot::Occupied { sequence, .. }) if *sequence == expected_sequence
        )
    }

    #[inline]
    fn remove_by_schedule(
        &mut self,
        slot_index: u32,
        expected_sequence: u32,
    ) -> Option<(SmallCallback, bool)> {
        match self.slots.get(slot_index as usize)? {
            PlanSlot::Occupied { sequence, .. } if *sequence == expected_sequence => {
                Some(self.vacate(slot_index))
            }
            _ => None,
        }
    }

    #[inline]
    fn remove_by_id(&mut self, plan_id: PlanId) -> Option<(SmallCallback, bool)> {
        let slot_index = plan_id.slot_index();
        match self.slots.get(slot_index as usize)? {
            PlanSlot::Occupied {
                generation_and_flags,
                ..
            } if (*generation_and_flags & GENERATION_MASK) == plan_id.generation() => {
                Some(self.vacate(slot_index))
            }
            _ => None,
        }
    }

    /// Empties an occupied slot, returning its callback and whether it was passive.
    ///
    /// A slot on its last generation is retired instead of reused, so a
    /// `PlanId` is never issued twice.
    #[inline]
    fn vacate(&mut self, slot_index: u32) -> (SmallCallback, bool) {
        let slot = &mut self.slots[slot_index as usize];
        let PlanSlot::Occupied {
            generation_and_flags,
            ..
        } = slot
        else {
            unreachable!("Ixa internal error: vacated an empty plan slot")
        };
        let is_passive = (*generation_and_flags & PASSIVE_FLAG) != 0;
        let generation = *generation_and_flags & GENERATION_MASK;
        let is_retired = generation == GENERATION_MASK;
        let vacant = PlanSlot::Vacant {
            generation: generation.wrapping_add(1) & GENERATION_MASK,
            next_free: self.free_head,
        };
        let previous = std::mem::replace(slot, vacant);
        if !is_retired {
            self.free_head = slot_index;
        }
        match previous {
            PlanSlot::Occupied { callback, .. } => (callback, is_passive),
            PlanSlot::Vacant { .. } => unreachable!(),
        }
    }

    fn set_sequence(&mut self, slot_index: u32, new_sequence: u32) {
        if let PlanSlot::Occupied { sequence, .. } = &mut self.slots[slot_index as usize] {
            *sequence = new_sequence;
        }
    }

    #[allow(dead_code)]
    fn clear(&mut self) {
        self.slots.clear();
        self.free_head = u32::MAX;
    }

    #[cfg(feature = "profiling")]
    fn capacity(&self) -> usize {
        self.slots.capacity()
    }
}

/// A 4-ary max-heap with better cache locality than `BinaryHeap` for large queues.
struct QuadHeap<T: Copy + Ord> {
    data: Vec<T>,
}

impl<T: Copy + Ord> QuadHeap<T> {
    fn new() -> Self {
        Self { data: Vec::new() }
    }

    #[inline]
    fn peek(&self) -> Option<&T> {
        self.data.first()
    }

    #[inline]
    fn push(&mut self, value: T) {
        let mut index = self.data.len();
        self.data.push(value);
        let data = self.data.as_mut_slice();
        while index > 0 {
            let parent = (index - 1) >> 2;
            let parent_value = data[parent];
            if value > parent_value {
                data[index] = parent_value;
                index = parent;
            } else {
                break;
            }
        }
        data[index] = value;
    }

    #[inline]
    fn pop(&mut self) -> Option<T> {
        let last = self.data.pop()?;
        if self.data.is_empty() {
            return Some(last);
        }
        let data = self.data.as_mut_slice();
        let top = data[0];
        let len = data.len();
        let mut index = 0;

        // Fast path: all 4 children exist (64 adjacent bytes for 16-byte keys).
        while (index << 2) + 4 < len {
            let first = (index << 2) + 1;
            let children = &data[first..first + 4];
            let (best_01, val_01) = if children[1] > children[0] {
                (first + 1, children[1])
            } else {
                (first, children[0])
            };
            let (best_23, val_23) = if children[3] > children[2] {
                (first + 3, children[3])
            } else {
                (first + 2, children[2])
            };
            let (best_child, best_value) = if val_23 > val_01 {
                (best_23, val_23)
            } else {
                (best_01, val_01)
            };
            if best_value > last {
                data[index] = best_value;
                index = best_child;
            } else {
                data[index] = last;
                return Some(top);
            }
        }

        // Tail: fewer than 4 children at the bottom level.
        let first = (index << 2) + 1;
        if first < len {
            let mut best_child = first;
            let mut best_value = data[first];
            for (offset, &candidate) in data[first + 1..len].iter().enumerate() {
                if candidate > best_value {
                    best_value = candidate;
                    best_child = first + 1 + offset;
                }
            }
            if best_value > last {
                data[index] = best_value;
                index = best_child;
            }
        }

        data[index] = last;
        Some(top)
    }

    #[allow(dead_code)]
    fn clear(&mut self) {
        self.data.clear();
    }

    fn as_slice(&self) -> &[T] {
        &self.data
    }

    /// Replaces the contents with `values` in any order.
    fn replace_with(&mut self, mut values: Vec<T>) {
        // A descending array is a valid max-heap.
        values.sort_unstable_by(|a, b| b.cmp(a));
        self.data = values;
    }

    #[cfg(feature = "profiling")]
    fn len(&self) -> usize {
        self.data.len()
    }

    #[cfg(feature = "profiling")]
    fn capacity(&self) -> usize {
        self.data.capacity()
    }
}

/// A priority queue that stores scheduled plans.
///
/// Regular plans are ordered by simulation time, execution phase, and insertion
/// order. Shutdown-time plans are ordered by execution phase and insertion
/// order; their stored time is only an internal constant and has no
/// simulation-time meaning.
pub(crate) struct PlanQueue {
    queue: QuadHeap<PlanSchedule>,
    shutdown_queue: QuadHeap<PlanSchedule>,
    slab: PlanSlab,
    /// Count of scheduled plans excluding passive and shutdown-time plans.
    regular_plan_count: usize,
    /// Monotonic sequence number used for FIFO tie-breaking.
    next_sequence: u32,
    /// Tracks the high water mark of plans in flight (scheduled but not yet executed).
    /// This is the max of the two heap lengths, not of the live slab count.
    #[cfg(feature = "profiling")]
    pub(crate) max_plans_in_flight: u64,
    #[cfg(feature = "profiling")]
    pub(crate) max_memory_in_use: u64,
}

impl PlanQueue {
    /// Create a new empty `PlanQueue`.
    #[must_use]
    pub(crate) fn new() -> PlanQueue {
        PlanQueue {
            queue: QuadHeap::new(),
            shutdown_queue: QuadHeap::new(),
            slab: PlanSlab::new(),
            regular_plan_count: 0,
            next_sequence: 0,
            #[cfg(feature = "profiling")]
            max_plans_in_flight: 0,
            #[cfg(feature = "profiling")]
            max_memory_in_use: 0,
        }
    }

    /// Add a regular plan to the queue at the specified time.
    ///
    /// Returns a [`PlanId`] for the newly-added plan that can be used to cancel it
    /// if needed.
    pub(crate) fn add_plan(
        &mut self,
        time: f64,
        callback: SmallCallback,
        phase: ExecutionPhase,
        is_passive: bool,
    ) -> PlanId {
        trace!("adding plan at {time}");
        let sequence = self.take_sequence();
        let plan_id = self.slab.insert(callback, sequence, is_passive);
        self.queue.push(PlanSchedule::new(
            sequence,
            plan_id.slot_index(),
            time,
            phase,
        ));
        if !is_passive {
            self.regular_plan_count += 1;
        }
        self.update_profiling_high_water_marks();

        plan_id
    }

    /// Add a shutdown-time plan.
    ///
    /// Shutdown-time plans have no simulation time. They are ordered by phase and
    /// insertion order.
    pub(crate) fn add_shutdown_plan(
        &mut self,
        callback: SmallCallback,
        phase: ExecutionPhase,
    ) -> PlanId {
        trace!("adding shutdown-time plan");
        let sequence = self.take_sequence();
        let plan_id = self.slab.insert(callback, sequence, true);
        self.shutdown_queue.push(PlanSchedule::new(
            sequence,
            plan_id.slot_index(),
            0.0,
            phase,
        ));
        self.update_profiling_high_water_marks();

        plan_id
    }

    #[inline]
    fn take_sequence(&mut self) -> u32 {
        if self.next_sequence == u32::MAX {
            self.renumber_sequences();
        }
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        sequence
    }

    /// Renumbers the scheduled plans from zero in their insertion order and
    /// drops the heap entries of canceled plans.
    ///
    /// Runs when the 32-bit sequence is used up, once per 2^32 plans at most.
    /// A `PlanId` does not hold the sequence, so ids stay valid.
    #[cold]
    fn renumber_sequences(&mut self) {
        let mut live_entries: Vec<(PlanSchedule, bool)> = Vec::new();
        for (heap, is_shutdown) in [(&self.queue, false), (&self.shutdown_queue, true)] {
            for &entry in heap.as_slice() {
                if self
                    .slab
                    .contains_schedule(entry.slot_index(), entry.sequence())
                {
                    live_entries.push((entry, is_shutdown));
                }
            }
        }
        live_entries.sort_unstable_by_key(|(entry, _)| entry.sequence());

        // At most 2^30 plans are live, so the new sequences fit with room to spare.
        self.next_sequence = live_entries.len() as u32;
        let mut regular_entries = Vec::new();
        let mut shutdown_entries = Vec::new();
        for (new_sequence, (entry, is_shutdown)) in live_entries.into_iter().enumerate() {
            let new_sequence = new_sequence as u32;
            self.slab.set_sequence(entry.slot_index(), new_sequence);
            let renumbered = entry.with_sequence(new_sequence);
            if is_shutdown {
                shutdown_entries.push(renumbered);
            } else {
                regular_entries.push(renumbered);
            }
        }
        self.queue.replace_with(regular_entries);
        self.shutdown_queue.replace_with(shutdown_entries);
    }

    /// Cancel a plan that has been added to either queue.
    pub(crate) fn cancel_plan(&mut self, plan_id: &PlanId) -> Option<SmallCallback> {
        trace!("cancel plan {plan_id:?}");
        // Remove the plan from the slab, leaving its heap entry to be skipped
        // when it reaches the root.
        self.slab
            .remove_by_id(*plan_id)
            .map(|(callback, is_passive)| {
                if !is_passive {
                    self.regular_plan_count -= 1;
                }
                callback
            })
    }

    /// Return the time the next plan is scheduled for, if there is one.
    #[must_use]
    pub(crate) fn next_time(&mut self) -> Option<f64> {
        while let Some(entry) = self.queue.peek() {
            // Only report the time if the plan has not been canceled.
            if self
                .slab
                .contains_schedule(entry.slot_index(), entry.sequence())
            {
                return Some(entry.time());
            }
            // Trim the canceled plan.
            self.queue.pop();
        }
        None
    }

    /// Completely empties the queue, including the plans scheduled at shutdown time.
    #[allow(dead_code)]
    pub(crate) fn clear(&mut self) {
        self.slab.clear();
        self.queue.clear();
        self.shutdown_queue.clear();
        self.regular_plan_count = 0;
        self.next_sequence = 0;
    }

    /// Retrieve the earliest regular plan only if the regular queue is active.
    ///
    /// The queue is active while at least one non-passive regular plan is
    /// scheduled. The returned plan is simply the next regular plan by time,
    /// phase, and insertion order; it may be passive. If no live non-passive
    /// regular plan is scheduled, this returns `None` without removing passive
    /// plans from the regular queue.
    pub(crate) fn pop_next_if_active(&mut self) -> Option<Plan> {
        if self.regular_plan_count == 0 {
            return None;
        }

        trace!("getting next plan");
        loop {
            // The `pop` should be infallible when the plan count is positive unless the
            // queue invariants have been violated.
            let entry = self
                .queue
                .pop()
                .expect("Ixa internal error: plan count was positive but no plan was available");

            // Discard any cancelled plans we encounter.
            if let Some((callback, is_passive)) = self
                .slab
                .remove_by_schedule(entry.slot_index(), entry.sequence())
            {
                if !is_passive {
                    self.regular_plan_count -= 1;
                }
                return Some(Plan {
                    time: entry.time(),
                    data: callback,
                });
            }
        }
    }

    /// Retrieve the earliest regular plan only if it is scheduled at `time`.
    ///
    /// Returns `None` without removing a future plan if the next regular plan is
    /// later than `time`.
    pub(crate) fn pop_next_at(&mut self, time: f64) -> Option<Plan> {
        loop {
            match self.queue.peek() {
                // Trim any cancelled plans
                Some(entry)
                    if !self
                        .slab
                        .contains_schedule(entry.slot_index(), entry.sequence()) =>
                {
                    self.queue.pop();
                }

                // Return only if the plan is scheduled for the given time
                Some(entry) if entry.time() == time => {
                    // The preceding `peek` proves that `pop` will return an entry.
                    let entry = self.queue.pop().unwrap();
                    let (callback, is_passive) = self
                        .slab
                        .remove_by_schedule(entry.slot_index(), entry.sequence())
                        .expect("Ixa internal error: live plan has no callback");
                    if !is_passive {
                        self.regular_plan_count -= 1;
                    }
                    return Some(Plan {
                        time,
                        data: callback,
                    });
                }

                // There are no plans scheduled at the given time
                _ => return None,
            }
        }
    }

    /// Retrieve the next shutdown-time plan.
    ///
    /// Returns the next shutdown-time plan if it exists or else `None` if the
    /// shutdown-time queue is empty.
    pub(crate) fn pop_next_shutdown(&mut self) -> Option<Plan> {
        trace!("getting next shutdown-time plan");
        std::iter::from_fn(|| self.shutdown_queue.pop()).find_map(|entry| {
            // If there's no live slab entry, the plan has been canceled, so discard
            // and pop another plan.
            let (callback, is_passive) = self
                .slab
                .remove_by_schedule(entry.slot_index(), entry.sequence())?;
            if !is_passive {
                self.regular_plan_count -= 1;
            }
            Some(Plan {
                time: entry.time(),
                data: callback,
            })
        })
    }

    fn update_profiling_high_water_marks(&mut self) {
        #[cfg(feature = "profiling")]
        {
            let plans_in_flight = self.queue.len() + self.shutdown_queue.len();
            self.max_plans_in_flight = self.max_plans_in_flight.max(plans_in_flight as u64);
            self.max_memory_in_use = self
                .max_memory_in_use
                .max(self.estimated_memory_in_use() as u64);
        }
    }

    #[cfg(feature = "profiling")]
    fn estimated_memory_in_use(&self) -> usize {
        let queue_bytes =
            (self.queue.capacity() + self.shutdown_queue.capacity()) * size_of::<PlanSchedule>();

        let slab_bytes = self.slab.capacity() * size_of::<PlanSlot>();

        queue_bytes + slab_bytes
    }
}

impl Default for PlanQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// A time, phase, sequence, and slab slot packed into a single `u128` for
/// ordering plans in a [`PlanQueue`].
///
/// Regular [`PlanSchedule`] objects are sorted in increasing order of time,
/// phase, and then insertion sequence. Shutdown-time schedules all have the same
/// internal time and are therefore sorted by phase and then insertion sequence.
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug, Clone, Copy)]
pub(crate) struct PlanSchedule {
    /// Packed as `!(ordered_time:64 | phase:2 | sequence:32 | slot_index:30)`
    /// so that the earliest plan has the largest key: one integer comparison
    /// per heap step, and four sibling keys take 64 adjacent bytes.
    key: u128,
}

const SLOT_INDEX_BITS: u32 = 30;
const PHASE_SHIFT: u32 = 62;
const SIGN_BIT: u64 = 1 << 63;

impl PlanSchedule {
    #[inline]
    fn new(sequence: u32, slot_index: u32, time: f64, phase: ExecutionPhase) -> Self {
        debug_assert!(!time.is_nan(), "Ixa internal error: plan time is NaN");
        debug_assert!(slot_index <= MAX_SLOT_INDEX);
        // Adding zero turns -0.0 into 0.0, so the two sort as equal times.
        let bits = (time + 0.0).to_bits();
        // Order-preserving map from non-NaN floats to unsigned integers.
        let ordered_time = if bits & SIGN_BIT == 0 {
            bits | SIGN_BIT
        } else {
            !bits
        };
        let low = ((phase as u64) << PHASE_SHIFT)
            | (u64::from(sequence) << SLOT_INDEX_BITS)
            | u64::from(slot_index);
        let ascending = (u128::from(ordered_time) << 64) | u128::from(low);
        Self { key: !ascending }
    }

    /// The same time, phase and slot with another sequence.
    fn with_sequence(self, sequence: u32) -> Self {
        let sequence_mask = u128::from(u32::MAX) << SLOT_INDEX_BITS;
        let ascending = (!self.key & !sequence_mask) | (u128::from(sequence) << SLOT_INDEX_BITS);
        Self { key: !ascending }
    }

    #[inline]
    fn slot_index(self) -> u32 {
        (!self.key as u32) & MAX_SLOT_INDEX
    }

    #[inline]
    fn sequence(self) -> u32 {
        ((!self.key as u64) >> SLOT_INDEX_BITS) as u32
    }

    #[inline]
    fn time(self) -> f64 {
        let ordered_time = (!self.key >> 64) as u64;
        let bits = if ordered_time & SIGN_BIT == 0 {
            !ordered_time
        } else {
            ordered_time & !SIGN_BIT
        };
        f64::from_bits(bits)
    }
}

/// A unique identifier for a plan scheduled on a [`Context`].
///
/// `PlanId` values are returned by [`Context::add_plan`] and related scheduling
/// methods, and can be passed to [`Context::cancel_plan`].
///
/// # Examples
///
/// ```
/// use ixa::{Context, PlanId};
///
/// let mut context = Context::new();
/// let plan_id: PlanId = context.add_plan(1.0, |_| {});
/// context.cancel_plan(&plan_id);
/// ```
#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub struct PlanId(pub(crate) u64);

impl PlanId {
    #[inline]
    fn from_parts(slot_index: u32, generation: u32) -> Self {
        Self((u64::from(generation) << 32) | u64::from(slot_index))
    }

    #[inline]
    fn slot_index(self) -> u32 {
        self.0 as u32
    }

    #[inline]
    fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }
}

/// A plan that holds a callback intended to be executed at the specified time.
pub(crate) struct Plan {
    pub time: f64,
    pub data: SmallCallback,
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::{BinaryHeap, VecDeque};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::rc::Rc;

    use super::{
        PlanId, PlanQueue, PlanSchedule, PlanSlot, QuadHeap, SmallCallback, GENERATION_MASK,
        INLINE_CALLBACK_SIZE,
    };
    use crate::context::{Context, ExecutionPhase};

    const PHASES: [ExecutionPhase; 3] = [
        ExecutionPhase::First,
        ExecutionPhase::Normal,
        ExecutionPhase::Last,
    ];

    /// Rounds of each randomized test, fewer under Miri, which is far slower.
    const ROUNDS: u64 = if cfg!(miri) { 10 } else { 300 };

    /// A small deterministic generator, so the tests need no RNG setup.
    struct TestRng(u64);

    impl TestRng {
        fn below(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % bound
        }
    }

    /// A plan as the reference model sees it.
    struct ModelPlan {
        time: f64,
        phase: ExecutionPhase,
        insertion_order: u32,
        plan_id: PlanId,
    }

    fn sort_model(model: &mut [ModelPlan]) {
        model.sort_by(|a, b| {
            a.time
                .partial_cmp(&b.time)
                .unwrap()
                .then(a.phase.cmp(&b.phase))
                .then(a.insertion_order.cmp(&b.insertion_order))
        });
    }

    fn callback(value: u32, observed: Rc<RefCell<Vec<u32>>>) -> SmallCallback {
        SmallCallback::new(move |_| observed.borrow_mut().push(value))
    }

    fn run_plan(plan: super::Plan, context: &mut Context) {
        plan.data.call(context);
    }

    #[test]
    fn empty_queue() {
        let mut plan_queue = PlanQueue::new();
        assert!(plan_queue.pop_next_if_active().is_none());
    }

    #[test]
    fn add_plans() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            3.0,
            callback(3, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        assert_eq!(plan_queue.next_time(), Some(1.0));

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);

        assert_eq!(plan_queue.next_time(), Some(2.0));
        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 2.0);
        run_plan(next_plan, &mut context);

        assert_eq!(plan_queue.next_time(), Some(3.0));
        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 3.0);
        run_plan(next_plan, &mut context);

        assert!(plan_queue.pop_next_if_active().is_none());
        assert_eq!(*observed.borrow(), vec![1, 2, 3]);
    }

    #[test]
    fn add_plans_at_same_time_with_same_phase() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            1.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);
        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);

        assert!(plan_queue.pop_next_if_active().is_none());
        assert_eq!(*observed.borrow(), vec![1, 2]);
    }

    #[test]
    fn add_plans_at_same_time_with_different_phase() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            1.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::First,
            false,
        );

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);
        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);

        assert!(plan_queue.pop_next_if_active().is_none());
        assert_eq!(*observed.borrow(), vec![2, 1]);
    }

    #[test]
    fn cancel_plan() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        let plan_to_cancel = plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            3.0,
            callback(3, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.cancel_plan(&plan_to_cancel);

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 3.0);
        run_plan(next_plan, &mut context);

        assert!(plan_queue.pop_next_if_active().is_none());
        assert_eq!(*observed.borrow(), vec![1, 3]);
    }

    #[test]
    fn canceling_stale_plan_id_after_slot_reuse_is_a_noop() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();

        let first_id = plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        let first_plan = plan_queue.pop_next_if_active().unwrap();
        run_plan(first_plan, &mut context);

        // Reuses slot 0 with generation 1.
        let second_id = plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        assert_eq!(first_id.slot_index(), second_id.slot_index());
        assert_ne!(first_id, second_id);

        // Canceling the old ID must not cancel the new plan in the same slot.
        assert!(plan_queue.cancel_plan(&first_id).is_none());

        let second_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(second_plan.time, 2.0);
        run_plan(second_plan, &mut context);
        assert_eq!(*observed.borrow(), vec![1, 2]);
    }

    struct DropCounter(Rc<Cell<usize>>);

    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// A callback holding a `DropCounter`, stored inline or, with padding, boxed.
    fn counting_callback(drops: &Rc<Cell<usize>>, is_boxed: bool, panics: bool) -> SmallCallback {
        let counter = DropCounter(Rc::clone(drops));
        if is_boxed {
            let padding = [0u64; 8];
            let closure = move |_: &mut Context| {
                let _held = (&counter, padding);
                assert!(!panics, "callback panicked on purpose");
            };
            assert!(size_of_val(&closure) > INLINE_CALLBACK_SIZE);
            SmallCallback::new(closure)
        } else {
            let closure = move |_: &mut Context| {
                let _held = &counter;
                assert!(!panics, "callback panicked on purpose");
            };
            assert!(size_of_val(&closure) <= INLINE_CALLBACK_SIZE);
            SmallCallback::new(closure)
        }
    }

    #[test]
    fn small_callback_drops_its_captures_exactly_once() {
        let mut context = Context::new();
        for is_boxed in [false, true] {
            let drops = Rc::new(Cell::new(0));

            // Dropped without being called.
            drop(counting_callback(&drops, is_boxed, false));
            assert_eq!(drops.get(), 1);

            // Called.
            counting_callback(&drops, is_boxed, false).call(&mut context);
            assert_eq!(drops.get(), 2);

            // Called and panicked.
            let callback = counting_callback(&drops, is_boxed, true);
            let result = catch_unwind(AssertUnwindSafe(|| callback.call(&mut context)));
            assert!(result.is_err());
            assert_eq!(drops.get(), 3);

            // Moved by a queue that reallocates, then half called and half dropped.
            let mut queue = VecDeque::new();
            for _ in 0..100 {
                queue.push_back(counting_callback(&drops, is_boxed, false));
            }
            for _ in 0..50 {
                queue.pop_front().unwrap().call(&mut context);
            }
            assert_eq!(drops.get(), 53);
            drop(queue);
            assert_eq!(drops.get(), 103);
        }
    }

    #[test]
    fn small_callback_holds_zero_sized_and_over_aligned_closures() {
        #[repr(align(64))]
        #[derive(Clone, Copy)]
        struct WideZeroSized;

        #[repr(align(64))]
        #[derive(Clone, Copy)]
        struct Wide(u8);

        let mut context = Context::new();
        let calls = Rc::new(Cell::new(0));

        // Zero-sized and over-aligned: boxed without an allocation.
        let wide = WideZeroSized;
        let closure = move |_: &mut Context| {
            let held = wide;
            assert_eq!(std::ptr::from_ref(&held).align_offset(64), 0);
        };
        assert_eq!(size_of_val(&closure), 0);
        SmallCallback::new(closure).call(&mut context);
        drop(SmallCallback::new(closure));

        // Over-aligned with data: the box keeps the alignment.
        let wide = Wide(7);
        let calls_clone = Rc::clone(&calls);
        let closure = move |_: &mut Context| {
            assert_eq!(std::ptr::from_ref(&wide).align_offset(64), 0);
            calls_clone.set(calls_clone.get() + u64::from(wide.0));
        };
        SmallCallback::new(closure).call(&mut context);
        assert_eq!(calls.get(), 7);

        // Exactly the inline size.
        let payload = [1u64, 2, 3];
        let calls_clone = Rc::clone(&calls);
        let closure = move |_: &mut Context| {
            calls_clone.set(calls_clone.get() + payload.iter().sum::<u64>());
        };
        assert_eq!(size_of_val(&closure), INLINE_CALLBACK_SIZE);
        SmallCallback::new(closure).call(&mut context);
        assert_eq!(calls.get(), 13);

        // A plain function item, zero-sized and stored inline.
        fn function_item(_: &mut Context) {}
        SmallCallback::new(function_item).call(&mut context);
    }

    #[test]
    fn small_callback_inline_large_overaligned_and_drop() {
        #[repr(align(16))]
        struct Aligned(u64);

        let drops = Rc::new(RefCell::new(0usize));
        let mut context = Context::new();

        // ZST
        let ran = Rc::new(RefCell::new(false));
        let ran_clone = Rc::clone(&ran);
        SmallCallback::new(move |_| *ran_clone.borrow_mut() = true).call(&mut context);
        assert!(*ran.borrow());

        // 32-byte inline closure
        let sum = Rc::new(RefCell::new(0u64));
        let sum_clone = Rc::clone(&sum);
        let payload = [1u64, 2, 3];
        SmallCallback::new(move |_| *sum_clone.borrow_mut() = payload.iter().sum())
            .call(&mut context);
        assert_eq!(*sum.borrow(), 6);

        // Large (>32B) boxed closure
        let big = [10u64; 8];
        let sum_clone = Rc::clone(&sum);
        SmallCallback::new(move |_| *sum_clone.borrow_mut() = big.iter().sum()).call(&mut context);
        assert_eq!(*sum.borrow(), 80);

        // Over-aligned (>8B) boxed closure
        let aligned = Aligned(42);
        let sum_clone = Rc::clone(&sum);
        SmallCallback::new(move |_| *sum_clone.borrow_mut() = aligned.0).call(&mut context);
        assert_eq!(*sum.borrow(), 42);

        // Drop without calling (both inline and boxed) runs closure Drop exactly once
        struct DropCounter(Rc<RefCell<usize>>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                *self.0.borrow_mut() += 1;
            }
        }
        {
            let counter_inline = DropCounter(Rc::clone(&drops));
            let _inline_cb = SmallCallback::new(move |_| {
                let _ = &counter_inline;
            });
            let counter_boxed = DropCounter(Rc::clone(&drops));
            let pad = [0u64; 8];
            let _boxed_cb = SmallCallback::new(move |_| {
                let _ = (&counter_boxed, pad);
            });
        }
        assert_eq!(*drops.borrow(), 2);
    }

    #[test]
    fn passive_only_plans_do_not_pop_during_active_execution() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            true,
        );

        assert_eq!(plan_queue.regular_plan_count, 0);
        assert!(plan_queue.pop_next_if_active().is_none());
        assert_eq!(plan_queue.next_time(), Some(1.0));
        assert!(observed.borrow().is_empty());
    }

    #[test]
    fn passive_plan_can_pop_before_later_non_passive_plan() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            true,
        );
        plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );

        assert_eq!(plan_queue.regular_plan_count, 1);
        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 1.0);
        run_plan(next_plan, &mut context);
        assert_eq!(plan_queue.regular_plan_count, 1);

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 2.0);
        run_plan(next_plan, &mut context);
        assert_eq!(plan_queue.regular_plan_count, 0);

        assert_eq!(*observed.borrow(), vec![1, 2]);
    }

    #[test]
    fn canceling_non_passive_plan_decrements_regular_count() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut plan_queue = PlanQueue::new();
        let non_passive = plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        let passive = plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            true,
        );

        assert_eq!(plan_queue.regular_plan_count, 1);
        plan_queue.cancel_plan(&passive);
        assert_eq!(plan_queue.regular_plan_count, 1);
        plan_queue.cancel_plan(&non_passive);
        assert_eq!(plan_queue.regular_plan_count, 0);
    }

    #[test]
    fn shutdown_plans_do_not_affect_regular_count() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_shutdown_plan(callback(1, Rc::clone(&observed)), ExecutionPhase::Normal);

        assert_eq!(plan_queue.regular_plan_count, 0);
        let next_plan = plan_queue.pop_next_shutdown().unwrap();
        run_plan(next_plan, &mut context);
        assert_eq!(plan_queue.regular_plan_count, 0);
        assert_eq!(*observed.borrow(), vec![1]);
    }

    #[test]
    fn next_time_ignores_canceled_root() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut plan_queue = PlanQueue::new();
        let plan_to_cancel = plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );

        plan_queue.cancel_plan(&plan_to_cancel);

        assert_eq!(plan_queue.next_time(), Some(2.0));
    }

    #[test]
    fn pop_next_at_leaves_future_plan_in_queue() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_plan(
            2.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );

        assert!(plan_queue.pop_next_at(1.0).is_none());

        let next_plan = plan_queue.pop_next_if_active().unwrap();
        assert_eq!(next_plan.time, 2.0);
        run_plan(next_plan, &mut context);
        assert_eq!(*observed.borrow(), vec![2]);
    }

    #[test]
    fn shutdown_plans_use_phase_and_fifo_order() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        plan_queue.add_shutdown_plan(callback(3, Rc::clone(&observed)), ExecutionPhase::Last);
        plan_queue.add_shutdown_plan(callback(1, Rc::clone(&observed)), ExecutionPhase::First);
        plan_queue.add_shutdown_plan(callback(2, Rc::clone(&observed)), ExecutionPhase::Normal);
        plan_queue.add_shutdown_plan(callback(4, Rc::clone(&observed)), ExecutionPhase::Last);

        while let Some(plan) = plan_queue.pop_next_shutdown() {
            run_plan(plan, &mut context);
        }

        assert_eq!(*observed.borrow(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn plan_ids_are_shared_between_regular_and_shutdown_queues() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut plan_queue = PlanQueue::new();
        let regular_id = plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        let shutdown_id =
            plan_queue.add_shutdown_plan(callback(2, Rc::clone(&observed)), ExecutionPhase::Normal);

        assert_ne!(regular_id, shutdown_id);
        assert_eq!(regular_id.0, 0);
        assert_eq!(shutdown_id.0, 1);
    }

    #[test]
    fn schedule_key_round_trips_time_and_sequence() {
        let times = [0.0, 1.5, 1e-300, 1e300, -2.5, -1e-300, f64::MIN, f64::MAX];
        for time in times {
            for sequence in [0u32, 1, 12_345, u32::MAX] {
                for slot_index in [0u32, 42, (1 << 30) - 1] {
                    let schedule =
                        PlanSchedule::new(sequence, slot_index, time, ExecutionPhase::Last);
                    assert_eq!(schedule.time(), time);
                    assert_eq!(schedule.sequence(), sequence);
                    assert_eq!(schedule.slot_index(), slot_index);
                }
            }
        }
        // Negative zero is the same time as zero.
        let schedule = PlanSchedule::new(3, 7, -0.0, ExecutionPhase::Normal);
        assert_eq!(schedule.time().to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn schedule_key_orders_by_time_then_phase_then_sequence() {
        let times = [-3.0, -1e-9, -0.0, 0.0, 1e-9, 1.0, 1.0 + f64::EPSILON, 7.5];
        let phases = [
            ExecutionPhase::First,
            ExecutionPhase::Normal,
            ExecutionPhase::Last,
        ];
        let mut schedules = Vec::new();
        for (time_index, &time) in times.iter().enumerate() {
            for &phase in &phases {
                for sequence in [time_index as u32, 100 + time_index as u32] {
                    schedules.push((time, phase, sequence));
                }
            }
        }
        for &(time_a, phase_a, seq_a) in &schedules {
            for &(time_b, phase_b, seq_b) in &schedules {
                // The earlier plan is the greater heap entry.
                let expected = time_b
                    .partial_cmp(&time_a)
                    .unwrap()
                    .then(phase_b.cmp(&phase_a))
                    .then(seq_b.cmp(&seq_a));
                let a = PlanSchedule::new(seq_a, 0, time_a, phase_a);
                let b = PlanSchedule::new(seq_b, 0, time_b, phase_b);
                assert_eq!(
                    a.cmp(&b),
                    expected,
                    "{time_a} {phase_a:?} {seq_a} vs {time_b} {phase_b:?} {seq_b}"
                );
            }
        }
    }

    #[test]
    fn quad_heap_matches_binary_heap() {
        let mut rng = TestRng(7);
        for round in 0..ROUNDS {
            let mut quad_heap = QuadHeap::new();
            let mut binary_heap = BinaryHeap::new();
            for _ in 0..=rng.below(400) {
                if rng.below(3) == 0 {
                    assert_eq!(quad_heap.pop(), binary_heap.pop());
                } else {
                    // Few distinct values in early rounds, so ties are common.
                    let value = rng.below(1 + round);
                    quad_heap.push(value);
                    binary_heap.push(value);
                }
                assert_eq!(quad_heap.peek(), binary_heap.peek());
            }
            while let Some(expected) = binary_heap.pop() {
                assert_eq!(quad_heap.pop(), Some(expected));
            }
            assert_eq!(quad_heap.pop(), None);
        }
    }

    #[test]
    fn queue_matches_a_sorted_model_through_adds_cancels_and_pops() {
        let mut rng = TestRng(11);
        for _ in 0..ROUNDS {
            let observed = Rc::new(RefCell::new(Vec::new()));
            let mut context = Context::new();
            let mut plan_queue = PlanQueue::new();
            let mut model: Vec<ModelPlan> = Vec::new();
            let mut expected = Vec::new();
            let mut insertion_order = 0;

            for _ in 0..rng.below(300) {
                match rng.below(5) {
                    0..=2 => {
                        let time = rng.below(8) as f64;
                        let phase = PHASES[rng.below(3) as usize];
                        let observed_clone = Rc::clone(&observed);
                        let callback = if rng.below(2) == 0 {
                            callback(insertion_order, observed_clone)
                        } else {
                            // Too large to store inline.
                            let padding = [insertion_order; 12];
                            SmallCallback::new(move |_| {
                                observed_clone.borrow_mut().push(padding[11]);
                            })
                        };
                        let plan_id = plan_queue.add_plan(time, callback, phase, false);
                        model.push(ModelPlan {
                            time,
                            phase,
                            insertion_order,
                            plan_id,
                        });
                        insertion_order += 1;
                    }
                    3 => {
                        if !model.is_empty() {
                            let index = rng.below(model.len() as u64) as usize;
                            let canceled = model.swap_remove(index);
                            assert!(plan_queue.cancel_plan(&canceled.plan_id).is_some());
                            assert!(plan_queue.cancel_plan(&canceled.plan_id).is_none());
                        }
                    }
                    _ => {
                        sort_model(&mut model);
                        if model.is_empty() {
                            assert!(plan_queue.pop_next_if_active().is_none());
                        } else {
                            let next = model.remove(0);
                            assert_eq!(plan_queue.next_time(), Some(next.time));
                            let plan = plan_queue.pop_next_if_active().unwrap();
                            assert_eq!(plan.time, next.time);
                            run_plan(plan, &mut context);
                            expected.push(next.insertion_order);
                        }
                    }
                }
            }

            sort_model(&mut model);
            for next in model {
                let plan = plan_queue.pop_next_if_active().unwrap();
                assert_eq!(plan.time, next.time);
                run_plan(plan, &mut context);
                expected.push(next.insertion_order);
            }
            assert!(plan_queue.pop_next_if_active().is_none());
            assert_eq!(*observed.borrow(), expected);
        }
    }

    #[test]
    fn using_up_the_sequence_renumbers_plans_and_keeps_their_order() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut context = Context::new();
        let mut plan_queue = PlanQueue::new();
        let add = |plan_queue: &mut PlanQueue, time: f64, value: u32| {
            let callback = callback(value, Rc::clone(&observed));
            plan_queue.add_plan(time, callback, ExecutionPhase::Normal, false)
        };

        // Sequences 0 to 3, with one canceled entry left in the heap.
        add(&mut plan_queue, 2.0, 1);
        let canceled_before = add(&mut plan_queue, 1.0, 99);
        let canceled_after = add(&mut plan_queue, 2.0, 98);
        plan_queue.add_shutdown_plan(callback(100, Rc::clone(&observed)), ExecutionPhase::Normal);
        plan_queue.cancel_plan(&canceled_before);

        // The last two sequences before the renumbering.
        plan_queue.next_sequence = u32::MAX - 2;
        add(&mut plan_queue, 2.0, 2);
        add(&mut plan_queue, 1.0, 3);
        assert_eq!(plan_queue.next_sequence, u32::MAX);

        // These would sort ahead of the earlier ties if the sequence wrapped.
        add(&mut plan_queue, 2.0, 4);
        plan_queue.add_shutdown_plan(callback(101, Rc::clone(&observed)), ExecutionPhase::Normal);
        add(&mut plan_queue, 1.0, 5);
        // Five live plans were renumbered 0 to 4, then three were added.
        assert_eq!(plan_queue.next_sequence, 8);
        assert_eq!(plan_queue.queue.as_slice().len(), 6);

        // An id issued before the renumbering still names its plan.
        assert!(plan_queue.cancel_plan(&canceled_after).is_some());
        assert!(plan_queue.cancel_plan(&canceled_before).is_none());

        while let Some(plan) = plan_queue.pop_next_if_active() {
            run_plan(plan, &mut context);
        }
        while let Some(plan) = plan_queue.pop_next_shutdown() {
            run_plan(plan, &mut context);
        }
        assert_eq!(*observed.borrow(), vec![3, 5, 1, 2, 4, 100, 101]);
    }

    #[test]
    fn a_slot_on_its_last_generation_is_not_reused() {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut plan_queue = PlanQueue::new();
        let first_id = plan_queue.add_plan(
            1.0,
            callback(1, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        plan_queue.pop_next_if_active().unwrap();

        // Stand in for the 2^31 - 2 reuses it takes to reach the last generation.
        plan_queue.slab.slots[0] = PlanSlot::Vacant {
            generation: GENERATION_MASK,
            next_free: u32::MAX,
        };
        let last_id = plan_queue.add_plan(
            1.0,
            callback(2, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        assert_eq!(last_id.slot_index(), 0);
        assert_eq!(last_id.generation(), GENERATION_MASK);
        plan_queue.pop_next_if_active().unwrap();

        let next_id = plan_queue.add_plan(
            1.0,
            callback(3, Rc::clone(&observed)),
            ExecutionPhase::Normal,
            false,
        );
        assert_eq!(next_id.slot_index(), 1);
        assert!(plan_queue.cancel_plan(&first_id).is_none());
        assert!(plan_queue.cancel_plan(&last_id).is_none());
        assert!(plan_queue.cancel_plan(&next_id).is_some());
    }

    #[test]
    fn small_callback_is_neither_send_nor_sync() {
        // `check` is ambiguous, and this fails to compile, if the type has the trait.
        trait AmbiguousIfSend<Marker> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousIfSend<()> for T {}
        impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

        trait AmbiguousIfSync<Marker> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousIfSync<()> for T {}
        impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}

        <SmallCallback as AmbiguousIfSend<_>>::check();
        <SmallCallback as AmbiguousIfSync<_>>::check();
    }
}
