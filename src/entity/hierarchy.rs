//! Lightweight parent-child hierarchies and DAGs with arbitrary per-node data.
//!
//! [`define_hierarchy!`](crate::define_hierarchy) creates a typed entity ID
//! (`RegionId = EntityId<Region>`) and stores each node's parent(s), children,
//! and arbitrary (non-`Copy`) data in a compact data plugin, without any
//! [`Property`](crate::entity::property::Property) machinery. Nodes may have
//! zero, one, or multiple parents (for example, a school district belonging to
//! both a county and a health zone); single-parent trees use a dense 4-byte
//! parent fast path. Because node IDs are ordinary [`EntityId`]s, they compose
//! directly with [`define_network!`](crate::define_network),
//! [`EntityMap`](crate::data_structures::entity_map::EntityMap), and `Person`
//! properties.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::hash::Hash;

use smallvec::SmallVec;

use crate::entity::{ContextEntitiesExt, Entity, EntityId};
use crate::{Context, ContextBase, HashMap, HashSet};

/// A declared entity-backed hierarchy created with
/// [`define_hierarchy!`](crate::define_hierarchy).
pub trait Hierarchy: Entity + Copy {
    /// Per-node data stored with each node in this hierarchy (no `Copy` bound).
    type Data: 'static;

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &HierarchyStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut HierarchyStore<Self>;
}

/// Declares an entity-backed hierarchy with optional per-node data (defaulting
/// to `()`).
///
/// Generates `$name` (an [`Entity`]) and `<$name>Id = EntityId<$name>`, with
/// no properties registered on `$name`.
///
/// ```
/// use ixa::prelude::*;
///
/// define_hierarchy!(pub Region, data = String);
///
/// let mut context = Context::new();
/// let county = context.add_node(Region, None, "County q".to_string());
/// let health_zone = context.add_node(Region, None, "HealthZone k".to_string());
/// let district = context.add_node(Region, [county, health_zone], "District n".to_string());
/// let school = context.add_node(Region, Some(district), "School a".to_string());
/// assert_eq!(context.node_data(school), "School a");
/// assert!(context.hierarchy_contains(county, school));
/// assert!(context.hierarchy_contains(health_zone, school));
/// assert_eq!(context.children(district), &[school]);
/// ```
#[macro_export]
macro_rules! define_hierarchy {
    ($vis:vis $name:ident) => {
        $crate::define_hierarchy!($vis $name, data = ());
    };
    ($vis:vis $name:ident, data = $data:ty) => {
        #[allow(unused)]
        #[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
        $vis struct $name;

        $crate::impl_entity!($vis, $name);

        $crate::paste::paste! {
            $crate::define_data_plugin!(
                [<$name HierarchyPlugin>],
                $crate::entity::hierarchy::HierarchyStore<$name>,
                $crate::entity::hierarchy::HierarchyStore::default()
            );

            impl $crate::entity::hierarchy::Hierarchy for $name {
                type Data = $data;

                fn store<C: $crate::ContextBase>(
                    context: &C,
                ) -> &$crate::entity::hierarchy::HierarchyStore<Self> {
                    context.get_data([<$name HierarchyPlugin>])
                }

                fn store_mut<C: $crate::ContextBase>(
                    context: &mut C,
                ) -> &mut $crate::entity::hierarchy::HierarchyStore<Self> {
                    context.get_data_mut([<$name HierarchyPlugin>])
                }
            }
        }
    };
}

const NO_PARENT: u32 = u32::MAX;

/// Backing storage for one [`Hierarchy`], laid out as separate dense arrays so
/// hot ancestor walks only touch 4-byte parent indices without loading
/// children lists or payloads into cache. Nodes with multiple parents spill
/// their extra parents into `extra_parents`.
#[doc(hidden)]
pub struct HierarchyStore<H: Hierarchy> {
    parents: Vec<u32>,
    extra_parents: HashMap<u32, SmallVec<[u32; 2]>>,
    data: Vec<H::Data>,
    children: Vec<Vec<EntityId<H>>>,
}

impl<H: Hierarchy> Default for HierarchyStore<H> {
    fn default() -> Self {
        Self {
            parents: Vec::new(),
            extra_parents: HashMap::default(),
            data: Vec::new(),
            children: Vec::new(),
        }
    }
}

impl<H: Hierarchy> HierarchyStore<H> {
    #[inline]
    fn parent_index(&self, id: EntityId<H>) -> u32 {
        *self
            .parents
            .get(id.0)
            .expect("node was not created with add_node")
    }

    #[inline]
    fn parent_of(&self, id: EntityId<H>) -> Option<EntityId<H>> {
        let parent = self.parent_index(id);
        (parent != NO_PARENT).then(|| EntityId::new(parent as usize))
    }

    fn parents_of(&self, id: EntityId<H>) -> SmallVec<[EntityId<H>; 2]> {
        let mut result = SmallVec::new();
        let primary = self.parent_index(id);
        if primary != NO_PARENT {
            result.push(EntityId::new(primary as usize));
        }
        if !self.extra_parents.is_empty() {
            if let Some(extra) = self.extra_parents.get(&(id.0 as u32)) {
                for &parent in extra {
                    result.push(EntityId::new(parent as usize));
                }
            }
        }
        result
    }

    #[inline]
    fn contains(&self, ancestor: EntityId<H>, node: EntityId<H>) -> bool {
        let target = ancestor.0 as u32;
        let current = node.0 as u32;
        if current == target {
            return true;
        }
        if self.extra_parents.is_empty() {
            let mut cursor = current;
            loop {
                let parent = *self
                    .parents
                    .get(cursor as usize)
                    .expect("node was not created with add_node");
                if parent == NO_PARENT {
                    return false;
                }
                if parent == target {
                    return true;
                }
                cursor = parent;
            }
        }
        self.contains_dag(target, current)
    }

    fn contains_dag(&self, target: u32, start: u32) -> bool {
        let mut stack: SmallVec<[u32; 16]> = SmallVec::new();
        let mut visited: SmallVec<[u32; 16]> = SmallVec::new();
        stack.push(start);
        visited.push(start);
        while let Some(current) = stack.pop() {
            let primary = *self
                .parents
                .get(current as usize)
                .expect("node was not created with add_node");
            if primary != NO_PARENT {
                if primary == target {
                    return true;
                }
                if !visited.contains(&primary) {
                    visited.push(primary);
                    stack.push(primary);
                }
            }
            if let Some(extra) = self.extra_parents.get(&current) {
                for &parent in extra {
                    if parent == target {
                        return true;
                    }
                    if !visited.contains(&parent) {
                        visited.push(parent);
                        stack.push(parent);
                    }
                }
            }
        }
        false
    }

    fn add_parent_unchecked(&mut self, child: EntityId<H>, parent: EntityId<H>) -> bool {
        assert!(
            parent.0 < self.children.len(),
            "parent node was not created with add_node"
        );
        let child_idx = u32::try_from(child.0).expect("too many hierarchy nodes");
        let parent_idx = u32::try_from(parent.0).expect("too many hierarchy nodes");
        let primary = self.parents[child.0];
        if primary == parent_idx {
            return false;
        }
        if primary == NO_PARENT {
            self.parents[child.0] = parent_idx;
        } else {
            let extra = self.extra_parents.entry(child_idx).or_default();
            if extra.contains(&parent_idx) {
                return false;
            }
            extra.push(parent_idx);
        }
        self.children[parent.0].push(child);
        true
    }

    fn remove_child_link(&mut self, parent_idx: u32, child: EntityId<H>) {
        let siblings = &mut self.children[parent_idx as usize];
        if let Some(pos) = siblings.iter().position(|&id| id == child) {
            siblings.swap_remove(pos);
        }
    }
}

enum AncestorsInner<H: Hierarchy> {
    Tree {
        next: Option<EntityId<H>>,
    },
    Dag {
        queue: VecDeque<u32>,
        visited: SmallVec<[u32; 16]>,
    },
}

/// Iterator over a node and its ancestors, starting with the node itself and
/// walking upward. Zero-allocation for single-parent trees; deduplicated
/// breadth-first order for multi-parent DAGs.
pub struct Ancestors<'a, H: Hierarchy> {
    store: &'a HierarchyStore<H>,
    inner: AncestorsInner<H>,
}

impl<H: Hierarchy> Iterator for Ancestors<'_, H> {
    type Item = EntityId<H>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            AncestorsInner::Tree { next } => {
                let current = (*next)?;
                *next = self.store.parent_of(current);
                Some(current)
            }
            AncestorsInner::Dag { queue, visited } => {
                let current = queue.pop_front()?;
                let primary = self.store.parents[current as usize];
                if primary != NO_PARENT && !visited.contains(&primary) {
                    visited.push(primary);
                    queue.push_back(primary);
                }
                if let Some(extra) = self.store.extra_parents.get(&current) {
                    for &parent in extra {
                        if !visited.contains(&parent) {
                            visited.push(parent);
                            queue.push_back(parent);
                        }
                    }
                }
                Some(EntityId::new(current as usize))
            }
        }
    }
}

/// Hierarchy node creation, data access, and traversal helpers on [`Context`].
pub trait ContextHierarchyExt: ContextBase + ContextEntitiesExt + AsRef<Context> {
    /// Add a new node to hierarchy `H` with `parents` (`None` for a root,
    /// `Some(parent)` for a single parent, or `[parent_a, parent_b]` for
    /// multiple parents) and `data`.
    fn add_node<H: Hierarchy>(
        &mut self,
        _hierarchy: H,
        parents: impl IntoIterator<Item = EntityId<H>>,
        data: H::Data,
    ) -> EntityId<H> {
        let id = self
            .add_entity::<H, H>(H::default())
            .expect("hierarchy entity should not have required properties");
        let store = H::store_mut(self);
        assert_eq!(
            id.0,
            store.parents.len(),
            "hierarchy nodes must be created with add_node"
        );
        store.parents.push(NO_PARENT);
        store.data.push(data);
        store.children.push(Vec::new());
        for parent_id in parents {
            assert_ne!(parent_id, id, "cannot add {id:?} as its own parent");
            store.add_parent_unchecked(id, parent_id);
        }
        id
    }

    /// Borrow the data stored on `node`.
    #[inline]
    fn node_data<H: Hierarchy>(&self, node: EntityId<H>) -> &H::Data {
        H::store(self)
            .data
            .get(node.0)
            .expect("node was not created with add_node")
    }

    /// Mutably borrow the data stored on `node`.
    #[inline]
    fn node_data_mut<H: Hierarchy>(&mut self, node: EntityId<H>) -> &mut H::Data {
        H::store_mut(self)
            .data
            .get_mut(node.0)
            .expect("node was not created with add_node")
    }

    /// The primary direct parent of `node`, or `None` for a root.
    #[inline]
    fn parent_of<H: Hierarchy>(&self, node: EntityId<H>) -> Option<EntityId<H>> {
        H::store(self).parent_of(node)
    }

    /// Every direct parent of `node` (0 for a root, 1 in a tree, 2+ in a DAG).
    fn parents_of<H: Hierarchy>(&self, node: EntityId<H>) -> Vec<EntityId<H>> {
        H::store(self).parents_of(node).into_vec()
    }

    /// Add `parent` as a parent of `child`. Returns `true` if newly added.
    ///
    /// # Panics
    ///
    /// If `parent` is `child` itself or a descendant of `child`.
    fn add_parent<H: Hierarchy>(&mut self, child: EntityId<H>, parent: EntityId<H>) -> bool {
        let store = H::store_mut(self);
        assert!(
            !store.contains(child, parent),
            "adding parent {parent:?} to {child:?} would create a cycle"
        );
        store.add_parent_unchecked(child, parent)
    }

    /// Remove `parent` from `child`'s parents. Returns `true` if present.
    fn remove_parent<H: Hierarchy>(&mut self, child: EntityId<H>, parent: EntityId<H>) -> bool {
        let store = H::store_mut(self);
        let child_idx = child.0 as u32;
        let parent_idx = parent.0 as u32;
        if store.parent_index(child) == parent_idx {
            let promoted = store
                .extra_parents
                .get_mut(&child_idx)
                .and_then(|extra| (!extra.is_empty()).then(|| extra.remove(0)));
            if let Some(extra) = store.extra_parents.get(&child_idx) {
                if extra.is_empty() {
                    store.extra_parents.remove(&child_idx);
                }
            }
            store.parents[child.0] = promoted.unwrap_or(NO_PARENT);
            store.remove_child_link(parent_idx, child);
            return true;
        }
        if let Some(extra) = store.extra_parents.get_mut(&child_idx) {
            if let Some(pos) = extra.iter().position(|&id| id == parent_idx) {
                extra.remove(pos);
                if extra.is_empty() {
                    store.extra_parents.remove(&child_idx);
                }
                store.remove_child_link(parent_idx, child);
                return true;
            }
        }
        false
    }

    /// Replace all of `child`'s parents with `parent` (`None` to make it a root).
    ///
    /// # Panics
    ///
    /// If `parent` is `child` itself or a descendant of `child`.
    fn set_parent<H: Hierarchy>(&mut self, child: EntityId<H>, parent: Option<EntityId<H>>) {
        let store = H::store_mut(self);
        if let Some(parent_id) = parent {
            assert!(
                !store.contains(child, parent_id),
                "setting parent of {child:?} to {parent_id:?} would create a cycle"
            );
        }
        let child_idx = child.0 as u32;
        let old_primary = store.parent_index(child);
        if old_primary != NO_PARENT {
            store.remove_child_link(old_primary, child);
            store.parents[child.0] = NO_PARENT;
        }
        if let Some(old_extras) = store.extra_parents.remove(&child_idx) {
            for old_parent in old_extras {
                store.remove_child_link(old_parent, child);
            }
        }
        if let Some(new_id) = parent {
            store.add_parent_unchecked(child, new_id);
        }
    }

    /// Iterator over `node` and all its ancestors (starting with `node` itself).
    #[inline]
    fn ancestors<H: Hierarchy>(&self, node: EntityId<H>) -> Ancestors<'_, H> {
        let store = H::store(self);
        let inner = if store.extra_parents.is_empty() {
            AncestorsInner::Tree { next: Some(node) }
        } else {
            let start = node.0 as u32;
            let mut visited = SmallVec::new();
            visited.push(start);
            AncestorsInner::Dag {
                queue: VecDeque::from([start]),
                visited,
            }
        };
        Ancestors { store, inner }
    }

    /// Whether `node` is `ancestor` or a descendant of `ancestor`.
    #[inline]
    fn hierarchy_contains<H: Hierarchy>(&self, ancestor: EntityId<H>, node: EntityId<H>) -> bool {
        H::store(self).contains(ancestor, node)
    }

    /// First node in `ancestors(node)` (starting with `node` itself) for which
    /// `predicate` returns `true`.
    fn find_ancestor<H: Hierarchy>(
        &self,
        node: EntityId<H>,
        mut predicate: impl FnMut(&Context, EntityId<H>) -> bool,
    ) -> Option<EntityId<H>> {
        let context: &Context = self.as_ref();
        self.ancestors(node).find(|&id| predicate(context, id))
    }

    /// Direct children of `parent` as a borrowed slice.
    fn children<H: Hierarchy>(&self, parent: EntityId<H>) -> &[EntityId<H>] {
        H::store(self)
            .children
            .get(parent.0)
            .expect("node was not created with add_node")
    }

    /// `root` and every descendant of `root`, in deduplicated breadth-first order.
    fn subtree<H: Hierarchy>(&self, root: EntityId<H>) -> Vec<EntityId<H>> {
        let store = H::store(self);
        let mut result = vec![root];
        let mut queue = VecDeque::from([root]);
        if store.extra_parents.is_empty() {
            while let Some(current) = queue.pop_front() {
                for &child in &store.children[current.0] {
                    result.push(child);
                    queue.push_back(child);
                }
            }
            return result;
        }
        let mut seen = HashSet::default();
        seen.insert(root);
        while let Some(current) = queue.pop_front() {
            for &child in &store.children[current.0] {
                if seen.insert(child) {
                    result.push(child);
                    queue.push_back(child);
                }
            }
        }
        result
    }
}

impl ContextHierarchyExt for Context {}

/// Local get-or-create registry mapping external keys (such as FIPS codes,
/// zone IDs, or household IDs from a CSV line list) to compact typed IDs
/// (`EntityId<E>`, `SettingGroupId<S>`, etc.). Drop it after population
/// loading or keep it in a data plugin if lookups are needed later.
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
    pub fn get_or_create(
        &mut self,
        context: &mut Context,
        key: K,
        create: impl FnOnce(&mut Context) -> V,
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
    pub fn get_or_create_ref<Q>(
        &mut self,
        context: &mut Context,
        key: &Q,
        create: impl FnOnce(&mut Context) -> V,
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

    /// Look up the ID for `key`, if created.
    pub fn get<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key).copied()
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
    use super::*;
    use crate::prelude::*;

    #[derive(Debug, PartialEq)]
    pub struct AreaInfo {
        name: String,
        level: AreaLevel,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum AreaLevel {
        Country,
        State,
        County,
        Tract,
        Block,
    }

    define_hierarchy!(pub Area, data = AreaInfo);
    define_network!(Travel, Area, data = f64);

    #[test]
    fn arbitrary_depth_ancestors_data_and_subtree() {
        let mut context = Context::new();
        let country = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "US".into(),
                level: AreaLevel::Country,
            },
        );
        let state = context.add_node(
            Area,
            Some(country),
            AreaInfo {
                name: "IN".into(),
                level: AreaLevel::State,
            },
        );
        let county = context.add_node(
            Area,
            Some(state),
            AreaInfo {
                name: "Marion".into(),
                level: AreaLevel::County,
            },
        );
        let tract = context.add_node(
            Area,
            Some(county),
            AreaInfo {
                name: "3101".into(),
                level: AreaLevel::Tract,
            },
        );
        let block = context.add_node(
            Area,
            Some(tract),
            AreaInfo {
                name: "01".into(),
                level: AreaLevel::Block,
            },
        );

        assert_eq!(context.node_data(county).name, "Marion");
        context.node_data_mut(county).name = "Marion County".into();
        assert_eq!(context.node_data(county).name, "Marion County");

        let lineage: Vec<AreaId> = context.ancestors(block).collect();
        assert_eq!(lineage, vec![block, tract, county, state, country]);
        assert!(context.hierarchy_contains(country, block));
        assert!(context.hierarchy_contains(block, block));
        assert!(!context.hierarchy_contains(county, state));

        let found_state =
            context.find_ancestor(block, |ctx, id| ctx.node_data(id).level == AreaLevel::State);
        assert_eq!(found_state, Some(state));
        assert_eq!(context.children(state), &[county]);
        assert_eq!(context.subtree(state), vec![state, county, tract, block]);

        // Node IDs are ordinary EntityIds, so networks and EntityMaps work directly.
        context.add_edge_bidi(Travel, state, county, 0.2).unwrap();
        assert_eq!(context.get_degree(Travel, state), 1);
    }

    #[test]
    fn reparenting_updates_children_and_rejects_cycles() {
        let mut context = Context::new();
        let root_a = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "A".into(),
                level: AreaLevel::State,
            },
        );
        let root_b = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "B".into(),
                level: AreaLevel::State,
            },
        );
        let child = context.add_node(
            Area,
            Some(root_a),
            AreaInfo {
                name: "C".into(),
                level: AreaLevel::County,
            },
        );
        assert_eq!(context.children(root_a), &[child]);
        context.set_parent(child, Some(root_b));
        assert!(context.children(root_a).is_empty());
        assert_eq!(context.children(root_b), &[child]);
    }

    #[test]
    #[should_panic(expected = "would create a cycle")]
    fn set_parent_rejects_cycles() {
        let mut context = Context::new();
        let parent = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "P".into(),
                level: AreaLevel::State,
            },
        );
        let child = context.add_node(
            Area,
            Some(parent),
            AreaInfo {
                name: "C".into(),
                level: AreaLevel::County,
            },
        );
        context.set_parent(parent, Some(child));
    }

    #[test]
    fn id_registry_deduplicates_keys() {
        let mut context = Context::new();
        let mut ids: IdRegistry<String, AreaId> = IdRegistry::new();
        let state = ids.get_or_create_ref(&mut context, "18", |ctx| {
            ctx.add_node(
                Area,
                None,
                AreaInfo {
                    name: "Indiana".into(),
                    level: AreaLevel::State,
                },
            )
        });
        let same_state = ids.get_or_create_ref(&mut context, "18", |ctx| {
            ctx.add_node(
                Area,
                None,
                AreaInfo {
                    name: "duplicate".into(),
                    level: AreaLevel::State,
                },
            )
        });
        assert_eq!(state, same_state);
        assert_eq!(ids.get("18"), Some(state));
        assert_eq!(context.get_entity_count::<Area>(), 1);
    }

    #[test]
    fn multi_parent_dag_containment_ancestors_and_subtree() {
        let mut context = Context::new();
        let county_q = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "County q".into(),
                level: AreaLevel::County,
            },
        );
        let health_zone_k = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "HealthZone k".into(),
                level: AreaLevel::State,
            },
        );
        let county_r = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "County r".into(),
                level: AreaLevel::County,
            },
        );
        let district_n = context.add_node(
            Area,
            [county_q, health_zone_k],
            AreaInfo {
                name: "District n".into(),
                level: AreaLevel::Tract,
            },
        );
        let district_m = context.add_node(
            Area,
            [health_zone_k, county_r],
            AreaInfo {
                name: "District m".into(),
                level: AreaLevel::Tract,
            },
        );
        let school_a = context.add_node(
            Area,
            Some(district_n),
            AreaInfo {
                name: "School a".into(),
                level: AreaLevel::Block,
            },
        );
        let school_b = context.add_node(
            Area,
            Some(district_m),
            AreaInfo {
                name: "School b".into(),
                level: AreaLevel::Block,
            },
        );
        let school_c = context.add_node(
            Area,
            Some(district_m),
            AreaInfo {
                name: "School c".into(),
                level: AreaLevel::Block,
            },
        );

        assert_eq!(
            context.parents_of(district_n).as_slice(),
            &[county_q, health_zone_k]
        );
        assert!(context.hierarchy_contains(county_q, school_a));
        assert!(context.hierarchy_contains(health_zone_k, school_a));
        assert!(!context.hierarchy_contains(county_r, school_a));

        assert!(context.hierarchy_contains(health_zone_k, school_b));
        assert!(context.hierarchy_contains(county_r, school_b));
        assert!(!context.hierarchy_contains(county_q, school_b));

        assert_eq!(
            context.ancestors(school_b).collect::<Vec<_>>(),
            vec![school_b, district_m, health_zone_k, county_r]
        );
        assert_eq!(
            context.subtree(health_zone_k),
            vec![
                health_zone_k,
                district_n,
                district_m,
                school_a,
                school_b,
                school_c
            ]
        );

        // Removing the primary parent promotes the remaining parent cleanly.
        assert!(context.remove_parent(district_n, county_q));
        assert!(!context.hierarchy_contains(county_q, school_a));
        assert!(context.hierarchy_contains(health_zone_k, school_a));
        assert_eq!(context.parents_of(district_n).as_slice(), &[health_zone_k]);
    }
}
