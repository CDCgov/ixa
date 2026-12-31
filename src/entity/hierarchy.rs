//! Lightweight parent-child hierarchies (directed acyclic graphs) with arbitrary per-node data.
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

use std::collections::VecDeque;
use std::fmt::{self, Debug};
use std::hash::Hash;
use std::marker::PhantomData;

use smallvec::SmallVec;

use crate::data_structures::id_registry::IdRegistry;
use crate::entity::entity_set::{EntitySet, SourceSet};
use crate::entity::{ContextEntitiesExt, Entity, EntityId};
use crate::{Context, ContextBase, HashMap, HashSet, IxaError};

/// A declared entity-backed hierarchy created with
/// [`define_hierarchy!`](crate::define_hierarchy).
pub trait Hierarchy: Entity + Copy {
    /// Level tag stored per node (`Self` for unleveled hierarchies, or the
    /// generated `<Name>Level` enum for leveled hierarchies).
    type Level: HierarchyLevel<Hierarchy = Self>;

    /// Per-node data stored with each node in this hierarchy (no `Copy` bound).
    type Data: 'static;

    #[doc(hidden)]
    fn default_level() -> Option<Self::Level> {
        None
    }

    #[doc(hidden)]
    fn default_data() -> Option<Self::Data> {
        None
    }

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &HierarchyStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut HierarchyStore<Self>;
}

/// A level tag belonging to a [`Hierarchy`]. Implemented automatically by
/// [`define_hierarchy!`](crate::define_hierarchy) for the hierarchy marker
/// (unleveled) or its generated `<Name>Level` enum (leveled).
pub trait HierarchyLevel: Copy + Eq + 'static {
    type Hierarchy: Hierarchy<Level = Self>;
}

/// Autoref-specialization probe for the data of a loaded node that gives none:
/// `()` and `None` for those data types, otherwise the node is rejected. It
/// resolves only at a concrete type, so only `define_hierarchy!` uses it.
#[doc(hidden)]
pub struct NodeDataProbe<D>(pub PhantomData<D>);

#[doc(hidden)]
pub trait OmittableNodeData<D> {
    fn data_when_omitted(&self) -> Option<D>;
}

impl OmittableNodeData<()> for NodeDataProbe<()> {
    fn data_when_omitted(&self) -> Option<()> {
        Some(())
    }
}

impl<T> OmittableNodeData<Option<T>> for NodeDataProbe<Option<T>> {
    fn data_when_omitted(&self) -> Option<Option<T>> {
        Some(None)
    }
}

#[doc(hidden)]
pub trait RequiredNodeData<D> {
    fn data_when_omitted(&self) -> Option<D>;
}

impl<D> RequiredNodeData<D> for &NodeDataProbe<D> {
    fn data_when_omitted(&self) -> Option<D> {
        None
    }
}

/// Declares an entity-backed hierarchy with optional named levels and optional
/// per-node data (defaulting to `()`).
///
/// Generates `$name` (a zero-sized [`Entity`] struct) and
/// `<$name>Id = EntityId<$name>`, with no properties registered on `$name`.
/// With a `{ Level1, Level2, ... }` block, also generates a `Copy` enum
/// `<$name>Level` (1 byte per node) and associated constants
/// `$name::Level1`, `$name::Level2`, ... on `$name`.
///
/// Because level values have type `<$name>Level` rather than `$name`, passing
/// a level such as `Zone::School` to an entity query or `add_entity` does not
/// compile:
///
/// ```compile_fail
/// use ixa::prelude::*;
///
/// define_hierarchy!(pub Zone { County, School });
///
/// let context = Context::new();
/// let _ = context.query_entity_count(Zone::School);
/// ```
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
/// assert!(context.has_ancestor(school, county));
/// assert_eq!(context.children(district), &[school]);
/// ```
#[macro_export]
macro_rules! define_hierarchy {
    ($vis:vis $name:ident) => {
        $crate::define_hierarchy!(@unleveled $vis, $name, ());
    };
    ($vis:vis $name:ident, data = $data:ty) => {
        $crate::define_hierarchy!(@unleveled $vis, $name, $data);
    };
    ($vis:vis $name:ident { $first:ident $(, $rest:ident)* $(,)? }) => {
        $crate::define_hierarchy!(
            @leveled $vis, $name, { $first $(, $rest)* }, ()
        );
    };
    ($vis:vis $name:ident { $first:ident $(, $rest:ident)* $(,)? }, data = $data:ty) => {
        $crate::define_hierarchy!(
            @leveled $vis, $name, { $first $(, $rest)* }, $data
        );
    };
    (@unleveled $vis:vis, $name:ident, $data:ty) => {
        #[allow(unused)]
        #[derive(Default, Debug, PartialEq, Eq, Clone, Copy, Hash)]
        $vis struct $name;

        $crate::define_hierarchy!(@serde_unit $name);
        $crate::define_hierarchy!(
            @impl $vis, $name, $name, $data, ::core::option::Option::Some($name)
        );
    };
    (@leveled $vis:vis, $name:ident, { $first:ident $(, $rest:ident)* }, $data:ty) => {
        #[allow(unused)]
        #[derive(Default, Debug, PartialEq, Eq, Clone, Copy, Hash)]
        $vis struct $name;

        $crate::paste::paste! {
            #[allow(unused)]
            #[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
            $vis enum [<$name Level>] {
                $first,
                $($rest),*
            }

            impl $crate::__private::serde::Serialize for [<$name Level>] {
                fn serialize<S: $crate::__private::serde::Serializer>(
                    &self,
                    serializer: S,
                ) -> ::core::result::Result<S::Ok, S::Error> {
                    let name = match self {
                        Self::$first => stringify!($first),
                        $(Self::$rest => stringify!($rest),)*
                    };
                    serializer.serialize_str(name)
                }
            }

            impl<'de> $crate::__private::serde::Deserialize<'de> for [<$name Level>] {
                fn deserialize<D: $crate::__private::serde::Deserializer<'de>>(
                    deserializer: D,
                ) -> ::core::result::Result<Self, D::Error> {
                    struct LevelVisitor;
                    impl<'de> $crate::__private::serde::de::Visitor<'de> for LevelVisitor {
                        type Value = [<$name Level>];

                        fn expecting(
                            &self,
                            formatter: &mut ::core::fmt::Formatter<'_>,
                        ) -> ::core::fmt::Result {
                            formatter.write_str("a hierarchy level name")
                        }

                        fn visit_str<E: $crate::__private::serde::de::Error>(
                            self,
                            value: &str,
                        ) -> ::core::result::Result<Self::Value, E> {
                            const VARIANTS: &[&str] = &[stringify!($first), $(stringify!($rest)),*];
                            match value {
                                stringify!($first) => ::core::result::Result::Ok([<$name Level>]::$first),
                                $(stringify!($rest) => ::core::result::Result::Ok([<$name Level>]::$rest),)*
                                other => ::core::result::Result::Err(E::unknown_variant(other, VARIANTS)),
                            }
                        }
                    }
                    deserializer.deserialize_str(LevelVisitor)
                }
            }

            #[allow(non_upper_case_globals, unused)]
            impl $name {
                pub const $first: [<$name Level>] = [<$name Level>]::$first;
                $(pub const $rest: [<$name Level>] = [<$name Level>]::$rest;)*
            }

            $crate::define_hierarchy!(
                @impl $vis, $name, [<$name Level>], $data, ::core::option::Option::None
            );
        }
    };
    (@serde_unit $name:ident) => {
        impl $crate::__private::serde::Serialize for $name {
            fn serialize<S: $crate::__private::serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(stringify!($name))
            }
        }

        impl<'de> $crate::__private::serde::Deserialize<'de> for $name {
            fn deserialize<D: $crate::__private::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::core::result::Result<Self, D::Error> {
                struct MarkerVisitor;
                impl<'de> $crate::__private::serde::de::Visitor<'de> for MarkerVisitor {
                    type Value = $name;

                    fn expecting(
                        &self,
                        formatter: &mut ::core::fmt::Formatter<'_>,
                    ) -> ::core::fmt::Result {
                        formatter.write_str(stringify!($name))
                    }

                    fn visit_str<E: $crate::__private::serde::de::Error>(
                        self,
                        value: &str,
                    ) -> ::core::result::Result<Self::Value, E> {
                        if value == stringify!($name) {
                            ::core::result::Result::Ok($name)
                        } else {
                            ::core::result::Result::Err(
                                E::unknown_variant(value, &[stringify!($name)]),
                            )
                        }
                    }
                }
                deserializer.deserialize_str(MarkerVisitor)
            }
        }
    };
    (@impl $vis:vis, $name:ident, $level:ty, $data:ty, $default_level:expr) => {
        $crate::impl_entity!($vis, $name);

        $crate::paste::paste! {
            $crate::define_data_plugin!(
                [<$name HierarchyPlugin>],
                $crate::entity::hierarchy::HierarchyStore<$name>,
                $crate::entity::hierarchy::HierarchyStore::default()
            );

            impl $crate::entity::hierarchy::HierarchyLevel for $level {
                type Hierarchy = $name;
            }

            impl $crate::entity::hierarchy::Hierarchy for $name {
                type Level = $level;
                type Data = $data;

                fn default_level() -> ::core::option::Option<Self::Level> {
                    $default_level
                }

                fn default_data() -> ::core::option::Option<Self::Data> {
                    #[allow(unused_imports)]
                    use $crate::entity::hierarchy::{OmittableNodeData as _, RequiredNodeData as _};
                    (&$crate::entity::hierarchy::NodeDataProbe::<$data>(
                        ::core::marker::PhantomData,
                    ))
                        .data_when_omitted()
                }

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

/// Serializable node specification for loading a hierarchy from JSON, TOML, or
/// another `serde` format via [`ContextHierarchyExt::load_hierarchy`].
///
/// Supports both nested trees (via `children`) and flat or overlapping DAGs
/// (via `parents`, in any order). `K` defaults to `String` (suitable for names
/// or string FIPS codes such as `"18097"`), or can be a typed key such as `u32`.
///
/// - `level` may be omitted for unleveled hierarchies and is required for
///   leveled hierarchies.
/// - `data` may be omitted when the hierarchy's data is `()` or an `Option`
///   (which loads as `None`, as does a `null`), and is required otherwise.
/// - Each `load_hierarchy` call resolves ids only among its own nodes, so
///   nodes that refer to each other must be loaded in one call.
///
/// ```
/// use ixa::prelude::*;
///
/// define_hierarchy!(pub Region { State, County }, data = String);
///
/// let json = r#"[
///     {
///         "id": "18",
///         "level": "State",
///         "data": "Indiana",
///         "children": [
///             { "id": "18097", "level": "County", "data": "Marion County" }
///         ]
///     }
/// ]"#;
///
/// let nodes: Vec<HierarchyNode<Region>> = serde_json::from_str(json).unwrap();
/// let mut context = Context::new();
/// let regions = context.load_hierarchy(nodes).unwrap();
///
/// let indiana = regions.get("18").unwrap();
/// let marion = regions.get("18097").unwrap();
/// assert!(context.has_ancestor(marion, indiana));
/// assert_eq!(context.node_data(marion), "Marion County");
/// ```
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(bound(
    serialize = "K: serde::Serialize, H::Level: serde::Serialize, H::Data: serde::Serialize",
    deserialize = "K: serde::Deserialize<'de>, H::Level: serde::Deserialize<'de>, H::Data: serde::Deserialize<'de>",
))]
pub struct HierarchyNode<H: Hierarchy, K = String> {
    pub id: K,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<H::Level>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<K>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<H::Data>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<HierarchyNode<H, K>>,
}

impl<H: Hierarchy, K> Debug for HierarchyNode<H, K>
where
    K: Debug,
    H::Level: Debug,
    H::Data: Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HierarchyNode")
            .field("id", &self.id)
            .field("level", &self.level)
            .field("parents", &self.parents)
            .field("data", &self.data)
            .field("children", &self.children)
            .finish()
    }
}

impl<H: Hierarchy, K> Clone for HierarchyNode<H, K>
where
    K: Clone,
    H::Data: Clone,
{
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            level: self.level,
            parents: self.parents.clone(),
            data: self.data.clone(),
            children: self.children.clone(),
        }
    }
}

impl<H: Hierarchy, K> PartialEq for HierarchyNode<H, K>
where
    K: PartialEq,
    H::Data: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.level == other.level
            && self.parents == other.parents
            && self.data == other.data
            && self.children == other.children
    }
}

impl<H: Hierarchy, K> Eq for HierarchyNode<H, K>
where
    K: Eq,
    H::Data: Eq,
{
}

struct PendingNode<H: Hierarchy, K> {
    level: H::Level,
    data: H::Data,
    nested_parent: Option<usize>,
    explicit_parents: Vec<K>,
}

fn format_key_for_index<K: Debug>(key_to_index: &HashMap<K, usize>, target: usize) -> String {
    key_to_index
        .iter()
        .find(|&(_, &index)| index == target)
        .map_or_else(|| format!("#{target}"), |(key, _)| format!("{key:?}"))
}

fn flatten_hierarchy_nodes<H, K>(
    nodes: impl IntoIterator<Item = HierarchyNode<H, K>>,
    nested_parent: Option<usize>,
    key_to_index: &mut HashMap<K, usize>,
    pending: &mut Vec<PendingNode<H, K>>,
) -> Result<(), IxaError>
where
    H: Hierarchy,
    K: Eq + Hash + Debug,
{
    for node in nodes {
        if key_to_index.contains_key(&node.id) {
            return Err(IxaError::InvalidHierarchy {
                message: format!("duplicate node id {:?}", node.id),
            });
        }
        let Some(level) = node.level.or_else(H::default_level) else {
            return Err(IxaError::InvalidHierarchy {
                message: format!("missing level for node {:?}", node.id),
            });
        };
        let Some(data) = node.data.or_else(H::default_data) else {
            return Err(IxaError::InvalidHierarchy {
                message: format!("missing data for node {:?}", node.id),
            });
        };
        let index = pending.len();
        key_to_index.insert(node.id, index);
        pending.push(PendingNode {
            level,
            data,
            nested_parent,
            explicit_parents: node.parents,
        });
        flatten_hierarchy_nodes(node.children, Some(index), key_to_index, pending)?;
    }
    Ok(())
}

fn check_hierarchy_acyclic<K: Debug>(
    parents: &[SmallVec<[usize; 2]>],
    key_to_index: &HashMap<K, usize>,
) -> Result<(), IxaError> {
    // 0 = unvisited, 1 = on current DFS path, 2 = finished.
    let mut state = vec![0u8; parents.len()];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for start in 0..parents.len() {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        stack.push((start, 0));
        while let Some((node, next_parent)) = stack.last_mut() {
            let node = *node;
            if *next_parent < parents[node].len() {
                let parent = parents[node][*next_parent];
                *next_parent += 1;
                if state[parent] == 1 {
                    let child_label = format_key_for_index(key_to_index, node);
                    let parent_label = format_key_for_index(key_to_index, parent);
                    return Err(IxaError::InvalidHierarchy {
                        message: format!(
                            "cycle detected linking node {child_label} to parent {parent_label}"
                        ),
                    });
                }
                if state[parent] == 0 {
                    state[parent] = 1;
                    stack.push((parent, 0));
                }
            } else {
                state[node] = 2;
                stack.pop();
            }
        }
    }
    Ok(())
}

const NO_PARENT: u32 = u32::MAX;

/// Parent links of one hierarchy: each node's first parent in a dense array,
/// and any further parents in a side map that stays empty for a tree.
pub(crate) struct ParentLinks {
    parents: Vec<u32>,
    extra_parents: HashMap<u32, SmallVec<[u32; 2]>>,
}

impl ParentLinks {
    #[inline]
    fn is_tree(&self) -> bool {
        self.extra_parents.is_empty()
    }

    #[inline]
    fn parent_index(&self, node: u32) -> u32 {
        *self
            .parents
            .get(node as usize)
            .expect("node was not created with add_node")
    }

    /// Whether `target` is `node` or one of its ancestors.
    #[inline]
    fn contains(&self, target: u32, node: u32) -> bool {
        if node == target {
            return true;
        }
        if self.is_tree() {
            let mut cursor = node;
            loop {
                let parent = self.parent_index(cursor);
                if parent == NO_PARENT {
                    return false;
                }
                if parent == target {
                    return true;
                }
                cursor = parent;
            }
        }
        self.contains_dag(target, node)
    }

    fn contains_dag(&self, target: u32, start: u32) -> bool {
        let mut stack: SmallVec<[u32; 16]> = SmallVec::new();
        let mut visited: SmallVec<[u32; 16]> = SmallVec::new();
        stack.push(start);
        visited.push(start);
        while let Some(current) = stack.pop() {
            let primary = self.parent_index(current);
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
}

/// The set holding one node and all of its ancestors: the source behind the
/// [`EntitySet`] that [`ContextHierarchyExt::ancestors`] returns.
#[derive(Clone, Copy)]
pub(crate) struct AncestorSource<'a> {
    links: &'a ParentLinks,
    start: u32,
}

impl<'a> AncestorSource<'a> {
    // Kept out of line: inlined into `SourceSet::contains`, the walk made that
    // function too large to inline into the query intersection loop.
    #[inline(never)]
    pub(crate) fn contains(self, node: usize) -> bool {
        match u32::try_from(node) {
            Ok(node) => self.links.contains(node, self.start),
            Err(_) => false,
        }
    }

    /// Counts by walking, so the cost grows with the depth of the hierarchy.
    pub(crate) fn len(self) -> usize {
        self.walk().count()
    }

    pub(crate) fn same_set(&self, other: &Self) -> bool {
        std::ptr::eq(self.links, other.links) && self.start == other.start
    }

    #[inline]
    pub(crate) fn walk(self) -> AncestorWalk<'a> {
        let breadth_first = if self.links.is_tree() {
            None
        } else {
            Some(BreadthFirst::starting_at(self.start))
        };
        AncestorWalk {
            links: self.links,
            start: self.start,
            next: self.start,
            breadth_first,
        }
    }
}

/// Walk state for a hierarchy where some node has several parents. `order`
/// holds every node found so far, which makes it both the queue and the
/// record of what was already visited.
struct BreadthFirst {
    order: SmallVec<[u32; 16]>,
    cursor: usize,
}

impl BreadthFirst {
    #[inline(never)]
    fn starting_at(start: u32) -> Box<Self> {
        let mut order = SmallVec::new();
        order.push(start);
        Box::new(Self { order, cursor: 0 })
    }

    // Out of line, and given only this heap state: `AncestorWalk::next` is
    // inlined into the entity set iterator shared by every query, and a call
    // there that took a pointer to the iterator made the query loops slower.
    #[inline(never)]
    fn advance(&mut self, links: &ParentLinks) -> Option<usize> {
        let current = *self.order.get(self.cursor)?;
        self.cursor += 1;
        let primary = links.parent_index(current);
        if primary != NO_PARENT && !self.order.contains(&primary) {
            self.order.push(primary);
        }
        if let Some(extra) = links.extra_parents.get(&current) {
            for &parent in extra {
                if !self.order.contains(&parent) {
                    self.order.push(parent);
                }
            }
        }
        Some(current as usize)
    }
}

/// Iterates an [`AncestorSource`]: the node first, then its ancestors from
/// nearest to farthest. A tree follows the parent array with no allocation;
/// a hierarchy with multi-parent nodes is walked breadth first, each node once.
pub(crate) struct AncestorWalk<'a> {
    links: &'a ParentLinks,
    start: u32,
    next: u32,
    breadth_first: Option<Box<BreadthFirst>>,
}

impl AncestorWalk<'_> {
    /// Whether `node` is in the set this walk started from.
    #[inline]
    pub(crate) fn contains(&self, node: usize) -> bool {
        let source = AncestorSource {
            links: self.links,
            start: self.start,
        };
        source.contains(node)
    }
}

impl Iterator for AncestorWalk<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if let Some(breadth_first) = self.breadth_first.as_deref_mut() {
            return breadth_first.advance(self.links);
        }
        let current = self.next;
        if current == NO_PARENT {
            return None;
        }
        self.next = self.links.parent_index(current);
        Some(current as usize)
    }
}

impl std::iter::FusedIterator for AncestorWalk<'_> {}

/// Backing storage for one [`Hierarchy`], laid out as separate dense arrays so
/// hot ancestor walks only touch 4-byte parent indices without loading
/// children lists or payloads into cache.
#[doc(hidden)]
pub struct HierarchyStore<H: Hierarchy> {
    links: ParentLinks,
    levels: Vec<H::Level>,
    data: Vec<H::Data>,
    children: Vec<Vec<EntityId<H>>>,
}

impl<H: Hierarchy> Default for HierarchyStore<H> {
    fn default() -> Self {
        Self {
            links: ParentLinks {
                parents: Vec::new(),
                extra_parents: HashMap::default(),
            },
            levels: Vec::new(),
            data: Vec::new(),
            children: Vec::new(),
        }
    }
}

impl<H: Hierarchy> HierarchyStore<H> {
    #[inline]
    fn parent_of(&self, id: EntityId<H>) -> Option<EntityId<H>> {
        let parent = self.links.parent_index(id.0 as u32);
        (parent != NO_PARENT).then(|| EntityId::new(parent as usize))
    }

    fn parents_of(&self, id: EntityId<H>) -> SmallVec<[EntityId<H>; 2]> {
        let mut result = SmallVec::new();
        let primary = self.links.parent_index(id.0 as u32);
        if primary != NO_PARENT {
            result.push(EntityId::new(primary as usize));
        }
        if !self.links.is_tree() {
            if let Some(extra) = self.links.extra_parents.get(&(id.0 as u32)) {
                for &parent in extra {
                    result.push(EntityId::new(parent as usize));
                }
            }
        }
        result
    }

    /// Whether `ancestor` is `node` or one of its ancestors.
    #[inline]
    fn contains(&self, ancestor: EntityId<H>, node: EntityId<H>) -> bool {
        self.links.contains(ancestor.0 as u32, node.0 as u32)
    }

    fn add_parent_unchecked(&mut self, child: EntityId<H>, parent: EntityId<H>) {
        assert!(
            parent.0 < self.children.len(),
            "parent node was not created with add_node"
        );
        let child_idx = u32::try_from(child.0).expect("too many hierarchy nodes");
        let parent_idx = u32::try_from(parent.0).expect("too many hierarchy nodes");
        let primary = self.links.parents[child.0];
        if primary == parent_idx {
            return;
        }
        if primary == NO_PARENT {
            self.links.parents[child.0] = parent_idx;
        } else {
            let extra = self.links.extra_parents.entry(child_idx).or_default();
            if extra.contains(&parent_idx) {
                return;
            }
            extra.push(parent_idx);
        }
        self.children[parent.0].push(child);
    }
}

/// Hierarchy node creation, data access, and traversal helpers on [`Context`].
pub trait ContextHierarchyExt: ContextBase + ContextEntitiesExt {
    /// Add a new node to hierarchy `L::Hierarchy` at `level` (for an unleveled
    /// hierarchy, pass the hierarchy marker itself; for a leveled hierarchy,
    /// pass a level constant or enum variant like `Zone::County`) with
    /// `parents` (`None` for a top-level node, `Some(parent)` for a single
    /// parent, or `[parent_a, parent_b]` for multiple parents) and `data`.
    fn add_node<L: HierarchyLevel>(
        &mut self,
        level: L,
        parents: impl IntoIterator<Item = EntityId<L::Hierarchy>>,
        data: <L::Hierarchy as Hierarchy>::Data,
    ) -> EntityId<L::Hierarchy> {
        let id = self
            .add_entity::<L::Hierarchy, L::Hierarchy>(L::Hierarchy::default())
            .expect("hierarchy entity should not have required properties");
        let store = L::Hierarchy::store_mut(self);
        assert_eq!(
            id.0,
            store.links.parents.len(),
            "hierarchy nodes must be created with add_node"
        );
        store.links.parents.push(NO_PARENT);
        store.levels.push(level);
        store.data.push(data);
        store.children.push(Vec::new());
        for parent_id in parents {
            assert_ne!(parent_id, id, "cannot add {id:?} as its own parent");
            store.add_parent_unchecked(id, parent_id);
        }
        id
    }

    /// Link an existing `parent` above an existing `child`. Idempotent if
    /// `parent` is already a direct parent of `child`.
    ///
    /// # Panics
    ///
    /// If either node was not created with [`add_node`](Self::add_node), or if
    /// adding the link would introduce a cycle.
    fn add_parent<H: Hierarchy>(&mut self, child: EntityId<H>, parent: EntityId<H>) {
        let store = H::store_mut(self);
        assert!(
            child.0 < store.children.len(),
            "child node was not created with add_node"
        );
        assert!(
            parent.0 < store.children.len(),
            "parent node was not created with add_node"
        );
        assert!(
            !store.contains(child, parent),
            "adding {parent:?} as a parent of {child:?} would create a cycle"
        );
        store.add_parent_unchecked(child, parent);
    }

    /// Validate and load a collection of [`HierarchyNode`] definitions (for
    /// example, deserialized from JSON or TOML), returning an [`IdRegistry`]
    /// mapping each external key to its created [`EntityId`].
    ///
    /// Supports nested `children`, flat or out-of-order `parents`, and
    /// multi-parent DAGs. All keys, levels, data, parent references, and
    /// acyclicity are validated before mutating the context. Ids are resolved
    /// only among the nodes of one call.
    ///
    /// # Errors
    ///
    /// Returns [`IxaError::InvalidHierarchy`] if any node ID is duplicated, a
    /// required `level` or `data` field is missing, a parent ID is unknown, or
    /// the parent links form a cycle.
    fn load_hierarchy<H, K>(
        &mut self,
        nodes: impl IntoIterator<Item = HierarchyNode<H, K>>,
    ) -> Result<IdRegistry<K, EntityId<H>>, IxaError>
    where
        H: Hierarchy,
        K: Eq + Hash + Debug,
    {
        let mut key_to_index = HashMap::default();
        let mut pending = Vec::new();
        flatten_hierarchy_nodes(nodes, None, &mut key_to_index, &mut pending)?;

        let mut resolved_parents: Vec<SmallVec<[usize; 2]>> = Vec::with_capacity(pending.len());
        for (child_index, entry) in pending.iter().enumerate() {
            let mut parents = SmallVec::new();
            if let Some(parent_index) = entry.nested_parent {
                parents.push(parent_index);
            }
            for parent_key in &entry.explicit_parents {
                let Some(&parent_index) = key_to_index.get(parent_key) else {
                    let child_label = format_key_for_index(&key_to_index, child_index);
                    return Err(IxaError::InvalidHierarchy {
                        message: format!(
                            "node {child_label} references unknown parent {parent_key:?}"
                        ),
                    });
                };
                if !parents.contains(&parent_index) {
                    parents.push(parent_index);
                }
            }
            resolved_parents.push(parents);
        }

        check_hierarchy_acyclic(&resolved_parents, &key_to_index)?;

        let mut ids = Vec::with_capacity(pending.len());
        for entry in pending {
            ids.push(self.add_node(entry.level, None, entry.data));
        }
        for (child_index, parents) in resolved_parents.into_iter().enumerate() {
            for parent_index in parents {
                self.add_parent(ids[child_index], ids[parent_index]);
            }
        }

        let mut registry = IdRegistry::with_capacity(key_to_index.len());
        for (key, index) in key_to_index {
            registry.insert(key, ids[index]);
        }
        Ok(registry)
    }

    /// The level of `node` (for unleveled hierarchies, returns the hierarchy
    /// marker itself).
    #[inline]
    fn node_level<H: Hierarchy>(&self, node: EntityId<H>) -> H::Level {
        *H::store(self)
            .levels
            .get(node.0)
            .expect("node was not created with add_node")
    }

    /// First node in [`ancestors`](Self::ancestors) of `node` (starting with
    /// `node` itself) whose level equals `level`.
    #[inline]
    fn ancestor_at_level<H: Hierarchy>(
        &self,
        node: EntityId<H>,
        level: H::Level,
    ) -> Option<EntityId<H>> {
        self.ancestors_at_level(node, level).next()
    }

    /// Every node in [`ancestors`](Self::ancestors) of `node` (starting with
    /// `node` itself) whose level equals `level`, in deduplicated breadth-first
    /// order. Useful in DAG hierarchies where a node can sit under multiple
    /// ancestors at the same level (for example, a school district spanning two
    /// counties).
    #[inline]
    fn ancestors_at_level<H: Hierarchy>(
        &self,
        node: EntityId<H>,
        level: H::Level,
    ) -> impl Iterator<Item = EntityId<H>> + '_ {
        // Walks the parent links directly: going through the entity set that
        // `ancestors` returns costs a few nanoseconds per call.
        let source = AncestorSource {
            links: &H::store(self).links,
            start: node.0 as u32,
        };
        source
            .walk()
            .map(EntityId::new)
            .filter(move |&id| self.node_level(id) == level)
    }

    /// Every node in hierarchy `L::Hierarchy` created at `level`, in creation order.
    fn nodes_at_level<L: HierarchyLevel>(&self, level: L) -> Vec<EntityId<L::Hierarchy>> {
        L::Hierarchy::store(self)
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

    /// The first direct parent of `node`, or `None` for a top-level node.
    #[inline]
    fn parent_of<H: Hierarchy>(&self, node: EntityId<H>) -> Option<EntityId<H>> {
        H::store(self).parent_of(node)
    }

    /// Every direct parent of `node` (0 for a top-level node, 1 in a tree, 2+ in a DAG).
    fn parents_of<H: Hierarchy>(&self, node: EntityId<H>) -> Vec<EntityId<H>> {
        H::store(self).parents_of(node).into_vec()
    }

    /// The set of `node` and all its ancestors. Iterating it visits `node`
    /// first, then its ancestors from nearest to farthest; combining it with
    /// another set does not keep that order.
    ///
    /// Unlike [`has_ancestor`](Self::has_ancestor), which is strict
    /// (`has_ancestor(node, node)` is `false`), `ancestors(node)` includes
    /// `node` itself (`ancestors(node).contains(node)` is `true`) so callers
    /// such as policy inheritance and [`ancestor_at_level`](Self::ancestor_at_level)
    /// check `node` before walking upward.
    #[inline]
    fn ancestors<H: Hierarchy>(&self, node: EntityId<H>) -> EntitySet<'_, H> {
        let source = AncestorSource {
            links: &H::store(self).links,
            start: node.0 as u32,
        };
        EntitySet::from_source(SourceSet::Ancestors(source))
    }

    /// Whether `ancestor` is strictly above `node` through any chain of parents.
    /// A node is not its own ancestor (`has_ancestor(node, node)` is `false`;
    /// by contrast, [`ancestors`](Self::ancestors) includes `node` itself).
    #[inline]
    fn has_ancestor<H: Hierarchy>(&self, node: EntityId<H>, ancestor: EntityId<H>) -> bool {
        node != ancestor && H::store(self).contains(ancestor, node)
    }

    /// Whether `descendant` is strictly below `node` through any chain of
    /// children. A node is not its own descendant (`has_descendant(node, node)`
    /// is `false`; by contrast, [`descendants`](Self::descendants) includes
    /// `node` itself).
    #[inline]
    fn has_descendant<H: Hierarchy>(&self, node: EntityId<H>, descendant: EntityId<H>) -> bool {
        self.has_ancestor(descendant, node)
    }

    /// Direct children of `parent` as a borrowed slice.
    fn children<H: Hierarchy>(&self, parent: EntityId<H>) -> &[EntityId<H>] {
        H::store(self)
            .children
            .get(parent.0)
            .expect("node was not created with add_node")
    }

    /// `node` and every descendant of `node`, in deduplicated breadth-first
    /// order.
    ///
    /// Unlike [`has_descendant`](Self::has_descendant), which is strict,
    /// `descendants(node)` includes `node` itself.
    fn descendants<H: Hierarchy>(&self, node: EntityId<H>) -> Vec<EntityId<H>> {
        let store = H::store(self);
        let mut result = vec![node];
        let mut queue = VecDeque::from([node]);
        if store.links.is_tree() {
            while let Some(current) = queue.pop_front() {
                for &child in &store.children[current.0] {
                    result.push(child);
                    queue.push_back(child);
                }
            }
            return result;
        }
        let mut seen = HashSet::default();
        seen.insert(node);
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
    fn arbitrary_depth_ancestors_data_and_descendants() {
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

        let lineage: Vec<AreaId> = context.ancestors(block).to_owned_vec();
        assert_eq!(lineage, vec![block, tract, county, state, country]);
        assert!(context.has_ancestor(block, country));
        assert!(!context.has_ancestor(block, block));
        assert!(!context.has_ancestor(state, county));
        assert!(context.has_descendant(country, block));
        assert!(!context.has_descendant(block, block));
        assert!(!context.has_descendant(county, state));

        let found_state = context
            .ancestors(block)
            .into_iter()
            .find(|&id| context.node_data(id).level == AreaLevel::State);
        assert_eq!(found_state, Some(state));

        // `ancestors` is an entity set, so it answers membership and composes.
        let block_lineage = context.ancestors(block);
        assert!(block_lineage.contains(block));
        assert!(block_lineage.contains(country));
        assert!(!context.ancestors(county).contains(block));
        assert_eq!(block_lineage.try_len(), None);
        let below_county = block_lineage.difference(context.ancestors(county));
        assert_eq!(below_county.to_owned_vec(), vec![block, tract]);
        let mut visited = Vec::new();
        for node in context.ancestors(tract) {
            visited.push(node);
        }
        assert_eq!(visited, vec![tract, county, state, country]);

        assert_eq!(context.children(state), &[county]);
        assert_eq!(
            context.descendants(state),
            vec![state, county, tract, block]
        );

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
    fn multi_parent_dag_containment_ancestors_and_descendants() {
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
        assert!(context.has_ancestor(school_a, county_q));
        assert!(context.has_ancestor(school_a, health_zone_k));
        assert!(!context.has_ancestor(school_a, county_r));

        assert!(context.has_ancestor(school_b, health_zone_k));
        assert!(context.has_ancestor(school_b, county_r));
        assert!(!context.has_ancestor(school_b, county_q));

        assert_eq!(
            context.ancestors(school_b).to_owned_vec(),
            vec![school_b, district_m, health_zone_k, county_r]
        );
        assert!(context.ancestors(school_b).contains(county_r));
        assert!(!context.ancestors(school_b).contains(county_q));
        // What two schools in different counties have in common.
        let shared = context
            .ancestors(school_a)
            .intersection(context.ancestors(school_b));
        assert_eq!(shared.to_owned_vec(), vec![health_zone_k]);
        let either = context
            .ancestors(school_a)
            .union(context.ancestors(school_b));
        let mut either = either.to_owned_vec();
        either.sort();
        let mut expected = vec![
            school_a,
            school_b,
            district_n,
            district_m,
            county_q,
            county_r,
            health_zone_k,
        ];
        expected.sort();
        assert_eq!(either, expected);
        assert_eq!(
            context.descendants(health_zone_k),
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
    define_hierarchy!(LeveledUnit {
        County,
        HealthZone,
        District,
        School,
    });

    #[test]
    fn leveled_hierarchy_levels_ancestors_and_zst_unleveled() {
        // Both entity markers are zero-sized; leveled tags take 1 byte per node.
        assert_eq!(std::mem::size_of::<FlatRegion>(), 0);
        assert_eq!(std::mem::size_of::<LeveledUnit>(), 0);
        assert_eq!(std::mem::size_of::<LeveledUnitLevel>(), 1);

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
        assert_eq!(context.query_entity_count(LeveledUnit), 5);
        let level_label = match context.node_level(district) {
            LeveledUnitLevel::County => "county",
            LeveledUnitLevel::HealthZone => "health_zone",
            LeveledUnitLevel::District => "district",
            LeveledUnitLevel::School => "school",
        };
        assert_eq!(level_label, "district");
    }

    #[test]
    fn add_parent_links_out_of_order_and_ancestors_at_level_finds_all_matches() {
        let mut context = Context::new();
        // Create child before parents, then link afterwards.
        let school = context.add_node(LeveledUnit::School, None, ());
        let district = context.add_node(LeveledUnit::District, None, ());
        let county_a = context.add_node(LeveledUnit::County, None, ());
        let county_b = context.add_node(LeveledUnit::County, None, ());

        context.add_parent(school, district);
        context.add_parent(district, county_a);
        context.add_parent(district, county_b);
        // Duplicate link is idempotent.
        context.add_parent(district, county_a);

        assert_eq!(context.parents_of(district), vec![county_a, county_b]);
        assert!(context.has_ancestor(school, county_a));
        assert!(context.has_ancestor(school, county_b));
        assert_eq!(
            context
                .ancestors_at_level(school, LeveledUnit::County)
                .collect::<Vec<_>>(),
            vec![county_a, county_b]
        );
        assert_eq!(
            context.ancestor_at_level(school, LeveledUnit::County),
            Some(county_a)
        );
        assert_eq!(context.children(county_a), &[district]);
        assert_eq!(context.children(county_b), &[district]);
    }

    #[test]
    #[should_panic(expected = "would create a cycle")]
    fn add_parent_rejects_cycles() {
        let mut context = Context::new();
        let a = context.add_node(FlatRegion, None, ());
        let b = context.add_node(FlatRegion, Some(a), ());
        let c = context.add_node(FlatRegion, Some(b), ());
        context.add_parent(a, c);
    }

    #[test]
    #[should_panic(expected = "would create a cycle")]
    fn add_parent_rejects_self_parent() {
        let mut context = Context::new();
        let a = context.add_node(FlatRegion, None, ());
        context.add_parent(a, a);
    }

    #[test]
    #[should_panic(expected = "would create a cycle")]
    fn add_parent_rejects_cycle_in_dag_through_first_parent() {
        let mut context = Context::new();
        let top_a = context.add_node(FlatRegion, None, ());
        let top_b = context.add_node(FlatRegion, None, ());
        let mid = context.add_node(FlatRegion, [top_a, top_b], ());
        let leaf = context.add_node(FlatRegion, Some(mid), ());
        assert!(!FlatRegion::store(&context).links.is_tree());
        context.add_parent(top_a, leaf);
    }

    #[test]
    #[should_panic(expected = "would create a cycle")]
    fn add_parent_rejects_cycle_in_dag_through_second_parent() {
        let mut context = Context::new();
        let grand_b = context.add_node(FlatRegion, None, ());
        let top_a = context.add_node(FlatRegion, None, ());
        let top_b = context.add_node(FlatRegion, Some(grand_b), ());
        let mid = context.add_node(FlatRegion, [top_a, top_b], ());
        let leaf = context.add_node(FlatRegion, Some(mid), ());
        assert!(!FlatRegion::store(&context).links.is_tree());
        // Only closes a cycle by following `mid`'s second parent (`top_b`) up to `grand_b`.
        context.add_parent(grand_b, leaf);
    }

    define_hierarchy!(DiamondUnit {
        Country,
        State,
        County,
        District,
        School,
    });

    #[test]
    fn diamond_dag_is_valid_and_deduplicates_walks() {
        let mut context = Context::new();
        let country = context.add_node(DiamondUnit::Country, None, ());
        let state = context.add_node(DiamondUnit::State, Some(country), ());
        let county_a = context.add_node(DiamondUnit::County, Some(state), ());
        let county_b = context.add_node(DiamondUnit::County, Some(state), ());
        let district = context.add_node(DiamondUnit::District, [county_a, county_b], ());
        let school = context.add_node(DiamondUnit::School, Some(district), ());
        let unrelated = context.add_node(DiamondUnit::State, None, ());

        // Adding a second diamond edge via `add_parent` in DAG mode must be accepted.
        let annex = context.add_node(DiamondUnit::District, Some(county_a), ());
        context.add_parent(annex, county_b);

        let links = &DiamondUnit::store(&context).links;
        assert!(!links.is_tree());

        // `contains_dag` finds shared ancestors through either path and handles misses without looping.
        assert!(links.contains_dag(state.0 as u32, school.0 as u32));
        assert!(links.contains_dag(country.0 as u32, school.0 as u32));
        assert!(links.contains_dag(county_b.0 as u32, school.0 as u32));
        assert!(!links.contains_dag(unrelated.0 as u32, school.0 as u32));
        assert!(!links.contains_dag(school.0 as u32, country.0 as u32));

        assert!(context.has_ancestor(school, state));
        assert!(context.has_ancestor(school, country));
        assert!(!context.has_ancestor(school, unrelated));
        assert!(context.has_descendant(country, school));

        // `AncestorSource::len()` counts each shared ancestor once.
        let school_source = AncestorSource {
            links,
            start: school.0 as u32,
        };
        assert_eq!(school_source.len(), 6);
        let district_source = AncestorSource {
            links,
            start: district.0 as u32,
        };
        assert_eq!(district_source.len(), 5);

        // `ancestors` visits each node once in breadth-first order.
        assert_eq!(
            context.ancestors(school).to_owned_vec(),
            vec![school, district, county_a, county_b, state, country]
        );
        assert!(context.ancestors(school).contains(country));
        assert!(!context.ancestors(school).contains(unrelated));

        // `ancestors_at_level` yields both counties and deduplicates shared ancestors.
        assert_eq!(
            context
                .ancestors_at_level(school, DiamondUnit::County)
                .collect::<Vec<_>>(),
            vec![county_a, county_b]
        );
        assert_eq!(
            context
                .ancestors_at_level(school, DiamondUnit::State)
                .collect::<Vec<_>>(),
            vec![state]
        );
        assert_eq!(
            context
                .ancestors_at_level(school, DiamondUnit::Country)
                .collect::<Vec<_>>(),
            vec![country]
        );

        // `descendants` visits each shared descendant once in breadth-first order.
        assert_eq!(
            context.descendants(country),
            vec![country, state, county_a, county_b, district, annex, school]
        );
        assert_eq!(
            context.descendants(state),
            vec![state, county_a, county_b, district, annex, school]
        );
    }

    #[test]
    fn load_hierarchy_accepts_diamond_dag() {
        let json = r#"[
            {
                "id": "state",
                "level": "State",
                "data": "Indiana",
                "children": [
                    { "id": "county_a", "level": "County", "data": "County A" },
                    { "id": "county_b", "level": "County", "data": "County B" }
                ]
            },
            {
                "id": "tract",
                "level": "Tract",
                "parents": ["county_a", "county_b"],
                "data": "Shared Tract"
            }
        ]"#;
        let nodes: Vec<HierarchyNode<FipsRegion>> = serde_json::from_str(json).unwrap();
        let mut context = Context::new();
        let regions = context.load_hierarchy(nodes).unwrap();

        let state = regions.get("state").unwrap();
        let county_a = regions.get("county_a").unwrap();
        let county_b = regions.get("county_b").unwrap();
        let tract = regions.get("tract").unwrap();

        assert_eq!(
            context.ancestors(tract).to_owned_vec(),
            vec![tract, county_a, county_b, state]
        );
        assert_eq!(
            context
                .ancestors_at_level(tract, FipsRegion::State)
                .collect::<Vec<_>>(),
            vec![state]
        );
        assert_eq!(
            context.descendants(state),
            vec![state, county_a, county_b, tract]
        );
    }

    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct ZoneMeta {
        name: String,
        #[serde(default)]
        mask_factor: Option<f64>,
    }

    define_hierarchy!(
        FipsRegion {
            State,
            County,
            Tract
        },
        data = String
    );
    define_hierarchy!(
        ConfigZone {
            County,
            HealthZone,
            SchoolDistrict,
            School,
        },
        data = ZoneMeta
    );

    #[test]
    fn load_hierarchy_from_json_nested_fips_tree() {
        let json = r#"[
            {
                "id": "01",
                "level": "State",
                "data": "Alabama",
                "children": [
                    {
                        "id": "01001",
                        "level": "County",
                        "data": "Autauga County",
                        "children": [
                            { "id": "01001020100", "level": "Tract", "data": "Tract 201" }
                        ]
                    }
                ]
            }
        ]"#;

        let nodes: Vec<HierarchyNode<FipsRegion>> = serde_json::from_str(json).unwrap();
        let mut context = Context::new();
        let regions = context.load_hierarchy(nodes).unwrap();

        let state = regions.get("01").unwrap();
        let county = regions.get("01001").unwrap();
        let tract = regions.get("01001020100").unwrap();
        assert_eq!(context.node_level(county), FipsRegion::County);
        assert_eq!(context.node_data(county), "Autauga County");
        assert!(context.has_ancestor(tract, state));
        assert_eq!(
            context.ancestor_at_level(tract, FipsRegion::State),
            Some(state)
        );
    }

    #[test]
    fn load_hierarchy_from_toml_out_of_order_dag_and_nested_children() {
        #[derive(serde::Deserialize)]
        struct Config {
            zones: Vec<HierarchyNode<ConfigZone>>,
        }

        // School appears before its parents, and district spans two overlapping parents.
        let toml_text = r#"
            [[zones]]
            id = "lincoln"
            level = "School"
            parents = ["northside"]
            data = { name = "Lincoln High" }

            [[zones]]
            id = "northside"
            level = "SchoolDistrict"
            parents = ["marion", "central_health"]
            data = { name = "Northside District" }

            [[zones]]
            id = "marion"
            level = "County"
            data = { name = "Marion County" }

            [[zones]]
            id = "central_health"
            level = "HealthZone"
            data = { name = "Central Health District", mask_factor = 0.6 }
        "#;

        let config: Config = toml::from_str(toml_text).unwrap();
        let mut context = Context::new();
        let zones = context.load_hierarchy(config.zones).unwrap();

        let marion = zones.get("marion").unwrap();
        let central = zones.get("central_health").unwrap();
        let lincoln = zones.get("lincoln").unwrap();
        assert!(context.has_ancestor(lincoln, marion));
        assert!(context.has_ancestor(lincoln, central));
        assert_eq!(
            context.ancestor_at_level(lincoln, ConfigZone::HealthZone),
            Some(central)
        );
        assert_eq!(context.node_data(central).mask_factor, Some(0.6));
    }

    #[test]
    fn load_hierarchy_omits_optional_level_and_data_and_supports_typed_keys() {
        // Unleveled + unit data: omit both `level` and `data`, use u32 keys.
        let json = r#"[
            {
                "id": 18,
                "children": [
                    { "id": 18097 },
                    { "id": 18057 }
                ]
            }
        ]"#;

        let nodes: Vec<HierarchyNode<FlatRegion, u32>> = serde_json::from_str(json).unwrap();
        let mut context = Context::new();
        let regions = context.load_hierarchy(nodes).unwrap();

        let indiana = regions.get(&18).unwrap();
        let marion = regions.get(&18097).unwrap();
        let hamilton = regions.get(&18057).unwrap();
        assert!(context.has_ancestor(marion, indiana));
        assert!(context.has_ancestor(hamilton, indiana));
        assert!(!context.has_ancestor(hamilton, marion));
    }

    define_hierarchy!(MaskZone { County, School }, data = Option<f64>);

    #[test]
    fn load_hierarchy_reads_omitted_or_null_option_data_as_none() {
        let json = r#"[
            { "id": "set", "level": "County", "data": 0.5 },
            { "id": "null", "level": "County", "data": null },
            { "id": "omitted", "level": "School", "parents": ["set"] }
        ]"#;
        let nodes: Vec<HierarchyNode<MaskZone>> = serde_json::from_str(json).unwrap();
        let mut context = Context::new();
        let zones = context.load_hierarchy(nodes).unwrap();
        assert_eq!(*context.node_data(zones.get("set").unwrap()), Some(0.5));
        assert_eq!(*context.node_data(zones.get("null").unwrap()), None);
        assert_eq!(*context.node_data(zones.get("omitted").unwrap()), None);

        // TOML has no null, so omission is the only way to write `None`.
        #[derive(serde::Deserialize)]
        struct Config {
            zones: Vec<HierarchyNode<MaskZone>>,
        }
        let config: Config = toml::from_str(
            r#"
            [[zones]]
            id = "county"
            level = "County"
            "#,
        )
        .unwrap();
        let mut context = Context::new();
        let zones = context.load_hierarchy(config.zones).unwrap();
        assert_eq!(*context.node_data(zones.get("county").unwrap()), None);
    }

    #[test]
    fn load_hierarchy_validates_and_leaves_context_unchanged_on_error() {
        let cases = [
            // Duplicate ID
            (
                r#"[
                    { "id": "a", "level": "State", "data": "A" },
                    { "id": "a", "level": "State", "data": "A2" }
                ]"#,
                "duplicate node id",
            ),
            // Missing level on leveled hierarchy
            (r#"[{ "id": "a", "data": "A" }]"#, "missing level"),
            // Missing data on hierarchy with custom data
            (r#"[{ "id": "a", "level": "State" }]"#, "missing data"),
            // Unknown parent reference
            (
                r#"[{ "id": "a", "level": "County", "parents": ["missing"], "data": "A" }]"#,
                "unknown parent",
            ),
            // Self-cycle
            (
                r#"[{ "id": "a", "level": "State", "parents": ["a"], "data": "A" }]"#,
                "cycle detected",
            ),
            // Multi-node cycle
            (
                r#"[
                    { "id": "a", "level": "State", "parents": ["c"], "data": "A" },
                    { "id": "b", "level": "County", "parents": ["a"], "data": "B" },
                    { "id": "c", "level": "Tract", "parents": ["b"], "data": "C" }
                ]"#,
                "cycle detected",
            ),
            // Cycle through nested children (node lists its own nested child in parents)
            (
                r#"[
                    {
                        "id": "a",
                        "level": "State",
                        "parents": ["b"],
                        "data": "A",
                        "children": [
                            { "id": "b", "level": "County", "data": "B" }
                        ]
                    }
                ]"#,
                "cycle detected",
            ),
            // Deeper cycle through nested children
            (
                r#"[
                    {
                        "id": "a",
                        "level": "State",
                        "parents": ["c"],
                        "data": "A",
                        "children": [
                            {
                                "id": "b",
                                "level": "County",
                                "data": "B",
                                "children": [
                                    { "id": "c", "level": "Tract", "data": "C" }
                                ]
                            }
                        ]
                    }
                ]"#,
                "cycle detected",
            ),
            // Cycle closing only through a node's second parent
            (
                r#"[
                    { "id": "top", "level": "State", "data": "Top" },
                    { "id": "a", "level": "County", "parents": ["top", "c"], "data": "A" },
                    { "id": "b", "level": "County", "parents": ["top", "a"], "data": "B" },
                    { "id": "c", "level": "Tract", "parents": ["b"], "data": "C" }
                ]"#,
                "cycle detected",
            ),
            // Cycle closing through an explicit second parent alongside a nested parent
            (
                r#"[
                    {
                        "id": "top",
                        "level": "State",
                        "data": "Top",
                        "children": [
                            {
                                "id": "a",
                                "level": "County",
                                "parents": ["b"],
                                "data": "A",
                                "children": [
                                    { "id": "b", "level": "Tract", "data": "B" }
                                ]
                            }
                        ]
                    }
                ]"#,
                "cycle detected",
            ),
        ];

        for (json, expected_fragment) in cases {
            let nodes: Vec<HierarchyNode<FipsRegion>> = serde_json::from_str(json).unwrap();
            let mut context = Context::new();
            let err = context.load_hierarchy(nodes).unwrap_err();
            assert!(
                err.to_string().contains(expected_fragment),
                "expected error containing {expected_fragment:?}, got {err}"
            );
            assert_eq!(context.query_entity_count(FipsRegion), 0);
        }
    }
}
