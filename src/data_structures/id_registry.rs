//! Get-or-create registry mapping external keys to compact typed IDs.

use std::borrow::Borrow;
use std::hash::Hash;

use crate::HashMap;

/// Local get-or-create registry mapping external keys (such as FIPS codes,
/// zone IDs, or household IDs from a CSV line list) to compact typed IDs
/// (`EntityId<E>`, `SettingGroupId<S>`, etc.). Drop it after population
/// loading or keep it in a data plugin if lookups are needed later.
#[derive(Debug, Clone)]
pub struct IdRegistry<K, V> {
    map: HashMap<K, V>,
}

impl<K, V> Default for IdRegistry<K, V> {
    fn default() -> Self {
        Self {
            map: HashMap::default(),
        }
    }
}

impl<K: Eq + Hash, V: Copy> IdRegistry<K, V> {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            map: HashMap::with_capacity_and_hasher(capacity, Default::default()),
        }
    }

    /// Return the ID for `key`, calling `create` on first use.
    pub fn get_or_create<C: ?Sized>(
        &mut self,
        context: &mut C,
        key: K,
        create: impl FnOnce(&mut C) -> V,
    ) -> V {
        if let Some(&id) = self.map.get(&key) {
            return id;
        }
        let id = create(context);
        self.map.insert(key, id);
        id
    }

    /// Return the ID for borrowed `key`, allocating an owned key only on first
    /// use (for example, `&str` keys into an `IdRegistry<String, SettingGroupId<Setting>>`).
    pub fn get_or_create_ref<C: ?Sized, Q>(
        &mut self,
        context: &mut C,
        key: &Q,
        create: impl FnOnce(&mut C) -> V,
    ) -> V
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ToOwned<Owned = K> + ?Sized,
    {
        if let Some(&id) = self.map.get(key) {
            return id;
        }
        let id = create(context);
        self.map.insert(key.to_owned(), id);
        id
    }

    /// Insert or replace the ID for `key`, returning any previous ID. Useful
    /// when the registry lives inside a `Context` data plugin and the ID is
    /// created before borrowing the plugin mutably.
    pub fn insert(&mut self, key: K, id: V) -> Option<V> {
        self.map.insert(key, id)
    }

    /// Look up the ID for `key`, if created.
    pub fn get<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key).copied()
    }

    /// Whether `key` is present in the registry.
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.contains_key(key)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::IdRegistry;

    #[test]
    fn works_with_generic_context_state() {
        fn register_name<C>(
            registry: &mut IdRegistry<String, usize>,
            state: &mut C,
            name: &str,
            f: impl FnOnce(&mut C) -> usize,
        ) -> usize {
            registry.get_or_create_ref(state, name, f)
        }

        let mut next_id = 0usize;
        let mut registry = IdRegistry::new();
        let a = register_name(&mut registry, &mut next_id, "alpha", |n| {
            let id = *n;
            *n += 1;
            id
        });
        let a_again = register_name(&mut registry, &mut next_id, "alpha", |n| {
            let id = *n;
            *n += 1;
            id
        });
        let b = registry.get_or_create(&mut next_id, "beta".to_string(), |n| {
            let id = *n;
            *n += 1;
            id
        });

        assert_eq!(a, 0);
        assert_eq!(a_again, 0);
        assert_eq!(b, 1);
        assert_eq!(next_id, 2);
        assert_eq!(registry.len(), 2);
        assert!(!registry.is_empty());
        assert_eq!(registry.get("alpha"), Some(0));
        assert!(registry.contains_key("beta"));
    }
}
