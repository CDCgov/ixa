/*!

A `PropertyValueStoreCore<E: Entity, P: Property<E>>` is the concrete type implementing the value storage.

This concrete type exists primarily to own the backing storage for non-derived properties and the `Index<E, P>`
instance, if there is one. It implements only the lowest level getters and setters for the property storage.
A higher level interface to the `Index` is provided through the `PropertyValueStore<E>` trait.

*/

use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use super::entity::{Entity, EntityId};
use super::property::{Property, PropertyInitializationKind};
use crate::entity::index::{PropertyIndex, PropertyIndexType};
use crate::entity::property_value_store::PropertyValueStore;
use crate::entity::value_change_counter::ValueChangeCounter;
use crate::Context;

/// Synchronous callback invoked on one side of a property change.
pub(crate) type PropertyChangeCallback<E> = Rc<dyn Fn(&Context, EntityId<E>)>;

/// Synchronous internal hook invoked before and after a property changes.
#[derive(Clone)]
pub(crate) struct PropertyChangeHook<E: Entity> {
    pub(crate) before: PropertyChangeCallback<E>,
    pub(crate) after: PropertyChangeCallback<E>,
}
/// The underlying storage type for property values.
pub(crate) type RawPropertyValueVec<P> = Vec<P>;

pub(crate) struct PropertyValueStoreCore<E: Entity, P: Property<E>> {
    /// The backing storage vector for the property. Always empty if the property is derived.
    pub(super) data: RawPropertyValueVec<P>,
    /// An index mapping `property_value` to `set_of_entities`, when indexing is enabled.
    pub(crate) index: Option<Box<dyn PropertyIndex<E, P>>>,
    /// Value change counters for this property.
    pub(crate) value_change_counters: Vec<RefCell<Box<dyn ValueChangeCounter<E, P>>>>,
    /// Synchronous internal hooks invoked when this property's value changes.
    pub(crate) change_hooks: Vec<(u64, PropertyChangeHook<E>)>,
    next_change_hook_id: u64,
}

impl<E: Entity, P: Property<E>> Default for PropertyValueStoreCore<E, P> {
    fn default() -> Self {
        Self {
            data: RawPropertyValueVec::default(),
            index: None,
            value_change_counters: Vec::new(),
            change_hooks: Vec::new(),
            next_change_hook_id: 0,
        }
    }
}

impl<E: Entity, P: Property<E>> PropertyValueStoreCore<E, P> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn new_boxed() -> Box<dyn PropertyValueStore<E>> {
        Box::new(Self::new())
    }

    #[must_use]
    pub(crate) fn index_type(&self) -> PropertyIndexType {
        self.index
            .as_deref()
            .map_or(PropertyIndexType::Unindexed, PropertyIndex::index_type)
    }

    /// Adds a value change counter and returns its ID.
    #[must_use]
    pub(crate) fn add_value_change_counter(
        &mut self,
        counter: Box<dyn ValueChangeCounter<E, P>>,
    ) -> usize {
        let counter_id = self.value_change_counters.len();
        self.value_change_counters.push(RefCell::new(counter));
        counter_id
    }

    /// Registers a synchronous change hook and returns an ID for removal.
    pub(crate) fn add_change_hook(&mut self, hook: PropertyChangeHook<E>) -> u64 {
        let id = self.next_change_hook_id;
        self.next_change_hook_id = self.next_change_hook_id.wrapping_add(1);
        self.change_hooks.push((id, hook));
        id
    }

    /// Removes a previously registered synchronous change hook.
    pub(crate) fn remove_change_hook(&mut self, id: u64) {
        self.change_hooks.retain(|&(hook_id, _)| hook_id != id);
    }

    /// Returns the property value for the given entity.
    #[must_use]
    pub(crate) fn get(&self, entity_id: EntityId<E>) -> P {
        debug_assert!(
            !P::is_derived(),
            "Ixa internal error: tried to get a derived property value from property value store",
        );
        self.data.get(entity_id.0).copied().unwrap_or_else(
            // `None` means index was out of bounds, which means the property has not been set.
            // Return the default.
            P::default_const,
        )
    }

    /// Sets the value for `entity_id` to `value`.
    pub(crate) fn set(&mut self, entity_id: EntityId<E>, value: P) {
        debug_assert!(
            !P::is_derived(),
            "Ixa internal error: tried to set a derived property value in property value store",
        );
        let index = entity_id.0;
        let len = self.data.len();

        if index < len {
            // The index is in bounds, so we can just set the value directly.
            self.data[index] = value;
            return;
        }

        // The index is out of bounds.

        if P::initialization_kind() == PropertyInitializationKind::Constant {
            // When a default constant value exists, we implement the optimization that we don't have to store those
            // default values.
            let default_value = P::default_const();

            // If we are trying to set the same value as the default, don't bother doing anything.
            if value == default_value {
                return;
            }

            // Pre-reserve exact capacity to avoid reallocations
            self.data.reserve(index + 1 - len);

            // Fill any missing slots up to (but not including) `index`
            self.data.resize(index, default_value);
            // ...and finally push the provided value
            self.data.push(value);
        } else if index == len {
            // This case occurs when adding a new entity. The optimization for default constants does not apply.
            self.data.push(value);
        } else {
            // No default property value, and we are trying to set a value for an index past the end of the vector.
            // This is an internal error, as we enforce the invariant that every property must have a value.
            unreachable!(
                "Ixa internal error: property storage state is inconsistent: one or more \
                 properties do not have values",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::EntityId;
    use crate::{define_entity, define_property};

    define_entity!(StoreCorePerson);
    define_property!(struct RequiredScore(u8), StoreCorePerson);
    #[test]
    #[should_panic(expected = "Ixa internal error: property storage state is inconsistent")]
    fn set_required_property_skipping_entity_id_panics() {
        let mut store = PropertyValueStoreCore::<StoreCorePerson, RequiredScore>::new();

        store.set(EntityId::new(1), RequiredScore(10));
    }
}
