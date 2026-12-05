//! Regions: nested areas such as states, counties and tracts, which a person
//! lives in and a setting group is located in. Their levels are declared
//! with [`define_regions!`](crate::define_regions).

use std::any::TypeId;
use std::fmt::{Debug, Display};
use std::hash::Hash;

use crate::entity::{Entity, EntityId};
use crate::hashing::one_shot_128;
use crate::{define_data_plugin, Context, ContextBase, HashMap};

/// Most levels a region can be nested, the outermost included.
pub const MAX_REGION_LEVELS: usize = 4;

const NO_REGION: u32 = u32::MAX;

/// A region and the regions it is inside, outermost first, padded with
/// `NO_REGION`.
pub(super) type RegionPath = [u32; MAX_REGION_LEVELS];

pub(super) const NO_PATH: RegionPath = [NO_REGION; MAX_REGION_LEVELS];

/// A level of regions, outermost first: a variant of the type made by
/// [`define_regions!`](crate::define_regions).
pub trait RegionLevel: Copy + Eq + Debug + 'static {
    /// The name of each level, outermost first.
    const NAMES: &'static [&'static str];

    /// Position among the levels: 0 for the outermost.
    fn index(self) -> usize;

    #[doc(hidden)]
    fn from_index(index: usize) -> Self;

    /// The level's name.
    fn name(self) -> &'static str {
        Self::NAMES[self.index()]
    }
}

/// Defines the levels regions nest in, outermost first, as an enum. Each is
/// named after its identifier or the string given. A context has one set of
/// levels.
///
/// ```
/// use ixa::core_epi::{RegionLevel, RegionsExt};
/// use ixa::prelude::*;
/// ixa::define_regions!(pub Region { State = "state", County = "county" });
///
/// let mut context = Context::new();
/// let indiana = context.region_for_key(Region::State, None, "18");
/// let marion = context.region_for_key(Region::County, Some(indiana), "18097");
/// assert_eq!(context.region_level::<Region>(marion), Region::County);
/// assert_eq!(Region::County.name(), "county");
/// assert_eq!(context.region_name(marion), "18097");
/// assert_eq!(context.region_at(marion, Region::State), Some(indiana));
/// assert_eq!(context.regions_at(Region::County), [marion]);
/// ```
#[macro_export]
macro_rules! define_regions {
    ($(#[$attribute:meta])* $vis:vis $name:ident { $($level:ident $(= $label:literal)?),+ $(,)? }) => {
        $(#[$attribute])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis enum $name {
            $($level),+
        }

        impl $crate::core_epi::RegionLevel for $name {
            const NAMES: &'static [&'static str] =
                &[$($crate::define_regions!(@name $level $(, $label)?)),+];

            fn index(self) -> usize {
                self as usize
            }

            fn from_index(index: usize) -> Self {
                [$($name::$level),+][index]
            }
        }

        const _: () = assert!(
            <$name as $crate::core_epi::RegionLevel>::NAMES.len()
                <= $crate::core_epi::MAX_REGION_LEVELS,
            "too many region levels"
        );
    };
    (@name $level:ident) => {
        stringify!($level)
    };
    (@name $level:ident, $label:literal) => {
        $label
    };
}

/// A region made by [`region_for_key`](RegionsExt::region_for_key). It
/// belongs to the context that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RegionId(u32);

impl RegionId {
    pub(super) fn index(self) -> u32 {
        self.0
    }
}

#[derive(Default)]
struct Regions {
    /// The level type the regions were made with.
    level_type: Option<TypeId>,
    /// By region.
    paths: Vec<RegionPath>,
    /// By region: the key it was made with, for reports.
    names: Vec<String>,
    /// By region: its position among the regions of its level.
    positions: Vec<usize>,
    /// The regions of each level, in the order they were made.
    by_level: [Vec<RegionId>; MAX_REGION_LEVELS],
    /// Regions by their parent (`NO_REGION` for an outermost one) and the
    /// hash of their key.
    keys: HashMap<(u32, u128), u32>,
    /// The region of each entity, by entity type. There are only ever a few
    /// types, so a scan beats a hash.
    entity_regions: Vec<(TypeId, Vec<u32>)>,
}

impl Regions {
    fn level(&self, region: RegionId) -> usize {
        let path = &self.paths[region.0 as usize];
        path.iter().position(|&id| id == region.0).unwrap()
    }

    fn check_level_type<L: RegionLevel>(&self) {
        assert!(
            self.level_type.is_none_or(|id| id == TypeId::of::<L>()),
            "regions were made with another level type than {}",
            std::any::type_name::<L>()
        );
    }

    fn of_entity<E: Entity>(&self, entity: EntityId<E>) -> Option<u32> {
        let entity_type = TypeId::of::<E>();
        let (_, regions) = self
            .entity_regions
            .iter()
            .find(|(id, _)| *id == entity_type)?;
        let region = *regions.get(entity.0)?;
        (region != NO_REGION).then_some(region)
    }
}

define_data_plugin!(RegionsPlugin, Regions, Regions::default());

/// The path of `region`, or of nowhere for `None`.
pub(super) fn region_path(context: &Context, region: Option<RegionId>) -> RegionPath {
    match region {
        Some(region) => context.get_data(RegionsPlugin).paths[region.0 as usize],
        None => NO_PATH,
    }
}

/// The path of the region `entity` was given with
/// [`set_region`](RegionsExt::set_region).
pub(super) fn entity_region_path<E: Entity>(context: &Context, entity: EntityId<E>) -> RegionPath {
    let regions = context.get_data(RegionsPlugin);
    match regions.of_entity(entity) {
        Some(region) => regions.paths[region as usize],
        None => NO_PATH,
    }
}

/// The regions on `path`, innermost first.
pub(super) fn regions_innermost_first(path: &RegionPath) -> impl Iterator<Item = u32> + '_ {
    path.iter().rev().copied().skip_while(|&id| id == NO_REGION)
}

/// Regions of a context, shared by every model on it.
pub trait RegionsExt: ContextBase {
    /// The region of `level` with external `key` inside `parent`, created on
    /// first use. `parent` is a region of the level above, or `None` for the
    /// outermost level. Keys are compared by hash among regions with the
    /// same parent, and kept as text for [`region_name`](Self::region_name).
    ///
    /// # Panics
    ///
    /// If `parent` is not of the level above `level`, or if regions were
    /// made with another level type.
    fn region_for_key<L: RegionLevel>(
        &mut self,
        level: L,
        parent: Option<RegionId>,
        key: impl Hash + Display,
    ) -> RegionId {
        let parent_index = parent.map_or(NO_REGION, |region| region.0);
        let lookup = (parent_index, one_shot_128(&key));
        let regions = self.get_data_mut(RegionsPlugin);
        let level_type = TypeId::of::<L>();
        assert!(
            *regions.level_type.get_or_insert(level_type) == level_type,
            "regions were made with another level type than {}",
            std::any::type_name::<L>()
        );
        let (mut path, parent_level) = match parent {
            Some(parent) => (
                regions.paths[parent.0 as usize],
                Some(regions.level(parent)),
            ),
            None => (NO_PATH, None),
        };
        let expected_level = parent_level.map_or(0, |level| level + 1);
        assert!(
            level.index() == expected_level,
            "a {} region must be inside a {} region",
            level.name(),
            match level.index() {
                0 => "no",
                index => L::NAMES[index - 1],
            }
        );
        if let Some(&index) = regions.keys.get(&lookup) {
            return RegionId(index);
        }
        let region = RegionId(u32::try_from(regions.paths.len()).expect("too many regions"));
        path[level.index()] = region.0;
        regions.paths.push(path);
        regions.names.push(key.to_string());
        regions
            .positions
            .push(regions.by_level[level.index()].len());
        regions.by_level[level.index()].push(region);
        regions.keys.insert(lookup, region.0);
        region
    }

    /// The region made with `key` inside `parent`, if any.
    fn region_by_key(&self, parent: Option<RegionId>, key: impl Hash) -> Option<RegionId> {
        let parent_index = parent.map_or(NO_REGION, |region| region.0);
        self.get_data(RegionsPlugin)
            .keys
            .get(&(parent_index, one_shot_128(&key)))
            .copied()
            .map(RegionId)
    }

    /// The level of `region`.
    fn region_level<L: RegionLevel>(&self, region: RegionId) -> L {
        let regions = self.get_data(RegionsPlugin);
        regions.check_level_type::<L>();
        L::from_index(regions.level(region))
    }

    /// The key `region` was made with, as text.
    fn region_name(&self, region: RegionId) -> &str {
        &self.get_data(RegionsPlugin).names[region.0 as usize]
    }

    /// The region `region` is directly inside, if any.
    fn region_parent(&self, region: RegionId) -> Option<RegionId> {
        let regions = self.get_data(RegionsPlugin);
        let level = regions.level(region);
        (level > 0).then(|| RegionId(regions.paths[region.0 as usize][level - 1]))
    }

    /// `region` itself or the region around it that is of `level`; `None`
    /// if `level` is below it.
    fn region_at<L: RegionLevel>(&self, region: RegionId, level: L) -> Option<RegionId> {
        let regions = self.get_data(RegionsPlugin);
        regions.check_level_type::<L>();
        let at_level = regions.paths[region.0 as usize][level.index()];
        (at_level != NO_REGION).then_some(RegionId(at_level))
    }

    /// Every region of `level`, in the order they were made.
    fn regions_at<L: RegionLevel>(&self, level: L) -> &[RegionId] {
        let regions = self.get_data(RegionsPlugin);
        regions.check_level_type::<L>();
        &regions.by_level[level.index()]
    }

    /// Position of `region` in [`regions_at`](Self::regions_at) for its
    /// level, e.g. to count by county in a `Vec`.
    fn region_position(&self, region: RegionId) -> usize {
        self.get_data(RegionsPlugin).positions[region.0 as usize]
    }

    /// Whether `inner` is `outer` or inside it.
    fn region_contains(&self, outer: RegionId, inner: RegionId) -> bool {
        self.get_data(RegionsPlugin).paths[inner.0 as usize].contains(&outer.0)
    }

    /// Set the region `entity` lives in, at any level; they are then also in
    /// every region it is inside.
    fn set_region<E: Entity>(&mut self, entity: EntityId<E>, region: RegionId) {
        let entity_type = TypeId::of::<E>();
        let stores = &mut self.get_data_mut(RegionsPlugin).entity_regions;
        let position = match stores.iter().position(|(id, _)| *id == entity_type) {
            Some(position) => position,
            None => {
                stores.push((entity_type, Vec::new()));
                stores.len() - 1
            }
        };
        let regions = &mut stores[position].1;
        if entity.0 >= regions.len() {
            regions.resize(entity.0 + 1, NO_REGION);
        }
        regions[entity.0] = region.0;
    }

    /// The region `entity` was given with [`set_region`](Self::set_region),
    /// if any.
    fn entity_region<E: Entity>(&self, entity: EntityId<E>) -> Option<RegionId> {
        self.get_data(RegionsPlugin).of_entity(entity).map(RegionId)
    }

    /// The region of `level` that `entity` lives in: the one they were given
    /// or one around it. `None` if they were given none, or one above
    /// `level`.
    fn region_of<E: Entity, L: RegionLevel>(
        &self,
        entity: EntityId<E>,
        level: L,
    ) -> Option<RegionId> {
        let region = self.get_data(RegionsPlugin).of_entity(entity)?;
        self.region_at(RegionId(region), level)
    }
}

impl RegionsExt for Context {}
