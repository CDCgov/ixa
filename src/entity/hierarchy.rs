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
pub trait Hierarchy: Entity + Copy + Eq {
    /// Per-node data stored with each node in this hierarchy (no `Copy` bound).
    type Data: 'static;

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &HierarchyStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut HierarchyStore<Self>;
}

#[doc(hidden)]
#[macro_export]
macro_rules! __impl_hierarchy {
    ($vis:vis, $name:ident, $data:ty) => {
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

/// Declares an entity-backed hierarchy with optional named levels and optional
/// per-node data (defaulting to `()`).
///
/// Generates `$name` (an [`Entity`]) and `<$name>Id = EntityId<$name>`, with
/// no properties registered on `$name`. Without a `{ Level1, Level2, ... }`
/// block, `$name` is a zero-sized struct; with one, `$name` is a `Copy` enum
/// whose variants tag each node's level (1 byte per node).
///
/// ```
/// use ixa::prelude::*;
///
/// // Unleveled hierarchy:
/// define_hierarchy!(pub Region, data = String);
///
/// // Leveled hierarchy:
/// define_hierarchy!(pub Zone {
///     County,
///     HealthZone,
///     SchoolDistrict,
///     School,
/// }, data = String);
///
/// let mut context = Context::new();
/// let county = context.add_node(Zone::County, None, "County q".to_string());
/// let health_zone = context.add_node(Zone::HealthZone, None, "HealthZone k".to_string());
/// let district = context.add_node(Zone::SchoolDistrict, [county, health_zone], "District n".to_string());
/// let school = context.add_node(Zone::School, Some(district), "School a".to_string());
/// assert_eq!(context.node_level(school), Zone::School);
/// assert_eq!(context.node_data(school), "School a");
/// assert_eq!(context.ancestor_at_level(school, Zone::County), Some(county));
/// assert_eq!(context.ancestor_at_level(school, Zone::HealthZone), Some(health_zone));
/// assert!(context.hierarchy_contains(county, school));
/// assert_eq!(context.children(district), &[school]);
/// ```
#[macro_export]
macro_rules! define_hierarchy {
    ($vis:vis $name:ident) => {
        $crate::define_hierarchy!($vis $name, data = ());
    };
    ($vis:vis $name:ident, data = $data:ty) => {
        #[allow(unused)]
        #[derive(Default, Debug, PartialEq, Eq, Clone, Copy, Hash)]
        $vis struct $name;

        $crate::__impl_hierarchy!($vis, $name, $data);
    };
    ($vis:vis $name:ident { $first:ident $(, $rest:ident)* $(,)? }) => {
        $crate::define_hierarchy!($vis $name { $first $(, $rest)* }, data = ());
    };
    ($vis:vis $name:ident { $first:ident $(, $rest:ident)* $(,)? }, data = $data:ty) => {
        #[allow(unused)]
        #[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
        $vis enum $name {
            $first,
            $($rest),*
        }

        impl Default for $name {
            fn default() -> Self {
                Self::$first
            }
        }

        $crate::__impl_hierarchy!($vis, $name, $data);
    };
}

/// Inline builder macro for constructing a tree or DAG of hierarchy nodes and
/// binding each node's [`EntityId`] to a local variable.
///
/// Each entry has the shape:
/// `name [: Level] [[extra_parent, ...]] [= data_expr] [=> { children... }]`
///
/// - Omit `: Level` for unleveled hierarchies (`define_hierarchy!(Region)`).
/// - Omit `= data_expr` when `data = ()`.
/// - Nest children inside `=> { ... }` to attach the enclosing node as a parent.
/// - Add `[parent_a, parent_b]` to attach explicit parents (in addition to any
///   enclosing parent).
///
/// ```
/// use ixa::prelude::*;
///
/// define_hierarchy!(pub Zone {
///     County,
///     HealthZone,
///     SchoolDistrict,
///     School,
/// }, data = String);
///
/// let mut context = Context::new();
/// hierarchy!(&mut context, Zone {
///     marion: County = "Marion County".into(),
///     central: HealthZone = "Central Health".into(),
///     northside: SchoolDistrict [marion, central] = "Northside District".into() => {
///         lincoln: School = "Lincoln High".into(),
///     },
/// });
///
/// assert!(context.hierarchy_contains(marion, lincoln));
/// assert!(context.hierarchy_contains(central, lincoln));
/// assert_eq!(context.ancestor_at_level(lincoln, Zone::County), Some(marion));
/// ```
#[macro_export]
macro_rules! hierarchy {
    ($ctx:expr, $($hierarchy:ident)::+ { $($body:tt)* }) => {
        $crate::__hierarchy_nodes!($ctx, [$($hierarchy)::+], []; $($body)*);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __hierarchy_nodes {
    ($ctx:expr, [$($h:tt)+], [$($parents:expr),*];) => {};
    ($ctx:expr, [$($h:tt)+], [$($parents:expr),*]; , $($rest:tt)*) => {
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$($parents),*]; $($rest)*);
    };
    ($ctx:expr, [$($h:tt)+], [$($parents:expr),*]; $var:ident : $level:ident $($rest:tt)*) => {
        $crate::__hierarchy_parents!($ctx, [$($h)+], [$($parents),*], $var, $($h)+::$level; $($rest)*);
    };
    ($ctx:expr, [$($h:tt)+], [$($parents:expr),*]; $var:ident $($rest:tt)*) => {
        $crate::__hierarchy_parents!($ctx, [$($h)+], [$($parents),*], $var, $($h)+; $($rest)*);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __hierarchy_parents {
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr;
        [$($extra:expr),* $(,)?] $($rest:tt)*
    ) => {
        $crate::__hierarchy_data!(
            $ctx,
            [$($h)+],
            [$($parents),*],
            $var,
            $node_level,
            [$($parents,)* $($extra),*];
            $($rest)*
        );
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr;
        $($rest:tt)*
    ) => {
        $crate::__hierarchy_data!(
            $ctx,
            [$($h)+],
            [$($parents),*],
            $var,
            $node_level,
            [$($parents),*];
            $($rest)*
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __hierarchy_data {
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
        = $data:expr => { $($children:tt)* } $($rest:tt)*
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            $data,
        );
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$var]; $($children)*);
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$($parents),*]; $($rest)*);
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
        = $data:expr , $($rest:tt)*
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            $data,
        );
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$($parents),*]; $($rest)*);
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
        = $data:expr
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            $data,
        );
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
        => { $($children:tt)* } $($rest:tt)*
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            (),
        );
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$var]; $($children)*);
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$($parents),*]; $($rest)*);
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
        , $($rest:tt)*
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            (),
        );
        $crate::__hierarchy_nodes!($ctx, [$($h)+], [$($parents),*]; $($rest)*);
    };
    (
        $ctx:expr,
        [$($h:tt)+],
        [$($parents:expr),*],
        $var:ident,
        $node_level:expr,
        [$($all_parents:expr),* $(,)?];
    ) => {
        let $var = $crate::entity::ContextHierarchyExt::add_node(
            &mut *$ctx,
            $node_level,
            [$($all_parents),*],
            (),
        );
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
    levels: Vec<H>,
    data: Vec<H::Data>,
    children: Vec<Vec<EntityId<H>>>,
}

impl<H: Hierarchy> Default for HierarchyStore<H> {
    fn default() -> Self {
        Self {
            parents: Vec::new(),
            extra_parents: HashMap::default(),
            levels: Vec::new(),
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
    /// Add a new node to hierarchy `H` at `level` (for an unleveled hierarchy,
    /// pass the hierarchy marker itself; for a leveled hierarchy, pass a level
    /// variant like `Zone::County`) with `parents` (`None` for a root,
    /// `Some(parent)` for a single parent, or `[parent_a, parent_b]` for
    /// multiple parents) and `data`.
    fn add_node<H: Hierarchy>(
        &mut self,
        level: H,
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
        store.levels.push(level);
        store.data.push(data);
        store.children.push(Vec::new());
        for parent_id in parents {
            assert_ne!(parent_id, id, "cannot add {id:?} as its own parent");
            store.add_parent_unchecked(id, parent_id);
        }
        id
    }

    /// The level of `node` (for unleveled hierarchies, returns the hierarchy
    /// marker itself).
    #[inline]
    fn node_level<H: Hierarchy>(&self, node: EntityId<H>) -> H {
        *H::store(self)
            .levels
            .get(node.0)
            .expect("node was not created with add_node")
    }

    /// First node in [`ancestors`](Self::ancestors) of `node` (starting with
    /// `node` itself) whose level equals `level`.
    #[inline]
    fn ancestor_at_level<H: Hierarchy>(&self, node: EntityId<H>, level: H) -> Option<EntityId<H>> {
        self.ancestors(node)
            .find(|&id| self.node_level(id) == level)
    }

    /// Every node in hierarchy `H` created at `level`, in creation order.
    fn nodes_at_level<H: Hierarchy>(&self, level: H) -> Vec<EntityId<H>> {
        H::store(self)
            .levels
            .iter()
            .enumerate()
            .filter(|&(_, &node_level)| node_level == level)
            .map(|(index, _)| EntityId::new(index))
            .collect()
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

        let found_state = context
            .ancestors(block)
            .find(|&id| context.node_data(id).level == AreaLevel::State);
        assert_eq!(found_state, Some(state));
        assert_eq!(context.children(state), &[county]);
        assert_eq!(context.subtree(state), vec![state, county, tract, block]);

        // Node IDs are ordinary EntityIds, so networks and EntityMaps work directly.
        context.add_edge_bidi(Travel, state, county, 0.2).unwrap();
        assert_eq!(context.get_degree(Travel, state), 1);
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
    }

    #[test]
    fn id_registry_insert_and_contains_key() {
        define_data_plugin!(
            TestRegionRegistryPlugin,
            IdRegistry<String, AreaId>,
            IdRegistry::new()
        );

        let mut context = Context::new();
        let node_a = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "A".into(),
                level: AreaLevel::State,
            },
        );
        let node_b = context.add_node(
            Area,
            None,
            AreaInfo {
                name: "B".into(),
                level: AreaLevel::State,
            },
        );

        let registry = context.get_data_mut(TestRegionRegistryPlugin);
        assert!(!registry.contains_key("A"));
        assert_eq!(registry.insert("A".to_string(), node_a), None);
        assert!(registry.contains_key("A"));
        assert_eq!(registry.get("A"), Some(node_a));
        assert_eq!(registry.insert("A".to_string(), node_b), Some(node_a));
        assert_eq!(registry.get("A"), Some(node_b));
    }

    define_hierarchy!(FlatRegion);
    define_hierarchy!(NamedRegion, data = String);
    define_hierarchy!(LeveledUnit {
        County,
        HealthZone,
        District,
        School,
    });
    mod nested {
        define_hierarchy!(pub ScopedZone {
            County,
            HealthZone,
            SchoolDistrict,
            School,
        }, data = String);
    }

    #[test]
    fn leveled_hierarchy_levels_ancestors_and_zst_unleveled() {
        // Unleveled hierarchies stay zero-sized so `levels: Vec<H>` allocates nothing.
        assert_eq!(std::mem::size_of::<FlatRegion>(), 0);
        assert_eq!(std::mem::size_of::<LeveledUnit>(), 1);

        let mut context = Context::new();
        let county = context.add_node(LeveledUnit::County, None, ());
        let health = context.add_node(LeveledUnit::HealthZone, None, ());
        let district = context.add_node(LeveledUnit::District, [county, health], ());
        let school_a = context.add_node(LeveledUnit::School, Some(district), ());
        let school_b = context.add_node(LeveledUnit::School, Some(district), ());

        assert_eq!(context.node_level(county), LeveledUnit::County);
        assert_eq!(context.node_level(school_a), LeveledUnit::School);
        assert_eq!(
            context.ancestor_at_level(school_a, LeveledUnit::School),
            Some(school_a)
        );
        assert_eq!(
            context.ancestor_at_level(school_a, LeveledUnit::District),
            Some(district)
        );
        assert_eq!(
            context.ancestor_at_level(school_a, LeveledUnit::County),
            Some(county)
        );
        assert_eq!(
            context.ancestor_at_level(school_a, LeveledUnit::HealthZone),
            Some(health)
        );
        assert_eq!(context.ancestor_at_level(county, LeveledUnit::School), None);
        assert_eq!(
            context.nodes_at_level(LeveledUnit::School),
            vec![school_a, school_b]
        );
        assert_eq!(context.nodes_at_level(LeveledUnit::County), vec![county]);
    }

    #[test]
    fn hierarchy_macro_builds_trees_and_dags_with_and_without_levels_or_data() {
        let mut context = Context::new();

        // 1. Unleveled, unit data.
        hierarchy!(&mut context, FlatRegion {
            us => {
                indiana => {
                    marion,
                    hamilton,
                }
                ohio
            }
        });
        assert!(context.hierarchy_contains(us, marion));
        assert!(context.hierarchy_contains(indiana, hamilton));
        assert!(!context.hierarchy_contains(ohio, marion));

        // 2. Unleveled, with data, passing an `&mut Context` variable.
        let ctx_ref = &mut context;
        hierarchy!(ctx_ref, NamedRegion {
            root = "Root".into() => {
                branch_a = "A".into() => {
                    leaf_1 = "Leaf 1".into(),
                },
                branch_b = "B".into(),
            },
        });
        assert_eq!(context.node_data(root), "Root");
        assert_eq!(context.node_data(leaf_1), "Leaf 1");
        assert!(context.hierarchy_contains(branch_a, leaf_1));
        assert!(!context.hierarchy_contains(branch_b, leaf_1));

        // 3. Leveled, unit data, top-level DAG parents.
        hierarchy!(&mut context, LeveledUnit {
            c1: County,
            hz1: HealthZone,
            d1: District [c1, hz1] => {
                s1: School,
            },
        });
        assert_eq!(context.parents_of(d1), vec![c1, hz1]);
        assert_eq!(context.ancestor_at_level(s1, LeveledUnit::County), Some(c1));
        assert_eq!(
            context.ancestor_at_level(s1, LeveledUnit::HealthZone),
            Some(hz1)
        );

        // 4. Module-qualified leveled hierarchy with data + nested extra DAG parent.
        hierarchy!(&mut context, nested::ScopedZone {
            central_health: HealthZone = "Central Health".into(),
            marion_county: County = "Marion County".into() => {
                // Combines enclosing parent `marion_county` with extra parent `central_health`.
                northside: SchoolDistrict [central_health] = "Northside".into() => {
                    lincoln: School = "Lincoln High".into(),
                },
            },
        });
        assert_eq!(context.node_data(lincoln), "Lincoln High");
        assert_eq!(
            context.parents_of(northside),
            vec![marion_county, central_health]
        );
        assert!(context.hierarchy_contains(marion_county, lincoln));
        assert!(context.hierarchy_contains(central_health, lincoln));
        assert_eq!(
            context.ancestor_at_level(lincoln, nested::ScopedZone::HealthZone),
            Some(central_health)
        );
    }
}
