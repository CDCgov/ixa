//! Group- and region-scoped modifiers on a person's [`Itinerary`], set with
//! [`set_itinerary_modifier_for`](crate::core_epi::SettingsExt::set_itinerary_modifier_for).

use std::any::{Any, TypeId};
use std::hash::Hash;
use std::marker::PhantomData;
use std::ops::{Bound, RangeBounds};

use smallvec::SmallVec;

use crate::core_epi::modifier_kinds::ModifierKey;
use crate::core_epi::regions::{
    entity_region_path, region_path, RegionId, RegionPath, MAX_REGION_LEVELS, NO_PATH, NO_REGION,
};
use crate::core_epi::settings::{region_of_setting, Itinerary, SettingKind, MAX_SETTINGS};
use crate::core_epi::transmission_modifier::parse_time_range;
use crate::entity::property_list::{values_for_entity, PropertyList};
use crate::entity::EntityId;
use crate::{Context, HashMap};

/// Redirects shares of a person's [`Itinerary`] from one setting kind to
/// another, e.g. moving school or workplace time to home during a closure or
/// mobility reduction.
///
/// Set with
/// [`set_itinerary_modifier_for`](crate::core_epi::SettingsExt::set_itinerary_modifier_for)
/// and cleared with
/// [`clear_itinerary_modifier`](crate::core_epi::SettingsExt::clear_itinerary_modifier).
#[derive(Clone, Debug, PartialEq)]
pub struct ItineraryModifier<S: SettingKind> {
    effect: Effect,
    scope: Scope,
    kind: PhantomData<S>,
}

#[derive(Clone, Debug, PartialEq)]
struct Effect {
    /// `redirects[from][to]` is the share of `from` moved to `to`.
    redirects: [[f64; MAX_SETTINGS]; MAX_SETTINGS],
    /// Bitmask of `from` settings with at least one non-zero redirect.
    from_mask: u8,
    /// Simulation-time window when this entry is active.
    active: (Bound<f64>, Bound<f64>),
}

impl Effect {
    fn is_neutral(&self) -> bool {
        self.from_mask == 0
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Scope {
    Everywhere,
    /// People living in one of these regions.
    Residents(Vec<RegionId>),
    /// People whose group of `setting` (by index) is located in one of these
    /// regions.
    SettingPlace {
        setting: usize,
        regions: Vec<RegionId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScopeKey {
    Everywhere,
    Residents(u32),
    SettingPlace { setting: usize, region: u32 },
}

impl<S: SettingKind> Default for ItineraryModifier<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: SettingKind> ItineraryModifier<S> {
    /// A modifier that changes nothing. Setting it clears the entry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            effect: Effect {
                redirects: [[0.0; MAX_SETTINGS]; MAX_SETTINGS],
                from_mask: 0,
                active: (Bound::Unbounded, Bound::Unbounded),
            },
            scope: Scope::Everywhere,
            kind: PhantomData,
        }
    }

    /// Redirect `share` (in `[0, 1]`) of a person's `from` itinerary weight to
    /// `to`. Multiple redirects from the same setting add up and must total at
    /// most `1.0`.
    ///
    /// # Panics
    ///
    /// If `share` is not finite or not in `[0, 1]`, or if total redirects out
    /// of `from` exceed `1.0`.
    #[must_use]
    pub fn redirect(mut self, from: S, to: S, share: f64) -> Self {
        assert!(
            share.is_finite() && (0.0..=1.0).contains(&share),
            "itinerary redirect share must be in [0, 1], got {share}"
        );
        if from == to || share == 0.0 {
            return self;
        }
        let row = &mut self.effect.redirects[from.index()];
        row[to.index()] += share;
        let sum: f64 = row.iter().sum();
        assert!(
            sum <= 1.0 + 1e-12,
            "redirects out of {from:?} sum to {sum}, exceeding 1.0"
        );
        self.effect.from_mask |= 1 << from.index();
        self
    }

    /// Limit the modifier to simulation times in `times`.
    ///
    /// # Panics
    ///
    /// If either bound is not finite, or if the start is after the end (or
    /// equal when either bound is excluded).
    #[must_use]
    pub fn clock_time(mut self, times: impl RangeBounds<f64>) -> Self {
        self.effect.active = parse_time_range(times);
        self
    }

    /// Cover only people whose residence region, set with
    /// [`set_region`](crate::core_epi::RegionsExt::set_region), is one of
    /// `regions` or inside one. When entries for nested regions or everywhere
    /// are both active under the same kind and property list, the most
    /// specific region wins.
    ///
    /// # Panics
    ///
    /// If [`where_setting_in`](Self::where_setting_in) was given too.
    #[must_use]
    pub fn for_residents_of(mut self, regions: impl IntoIterator<Item = RegionId>) -> Self {
        assert!(
            !matches!(self.scope, Scope::SettingPlace { .. }),
            "an itinerary modifier is for residents of regions or for a setting in regions, not both"
        );
        self.scope = Scope::Residents(regions.into_iter().collect());
        self
    }

    /// Cover only people whose group of `setting` is located, with
    /// [`set_setting_group_region`](crate::core_epi::SettingsExt::set_setting_group_region),
    /// in one of `regions` or inside one (for example, closing schools located
    /// in a county regardless of where their pupils live).
    ///
    /// # Panics
    ///
    /// If [`for_residents_of`](Self::for_residents_of) was given too.
    #[must_use]
    pub fn where_setting_in(
        mut self,
        setting: S,
        regions: impl IntoIterator<Item = RegionId>,
    ) -> Self {
        assert!(
            !matches!(self.scope, Scope::Residents(_)),
            "an itinerary modifier is for residents of regions or for a setting in regions, not both"
        );
        self.scope = Scope::SettingPlace {
            setting: setting.index(),
            regions: regions.into_iter().collect(),
        };
        self
    }

    pub(super) fn regions(&self) -> &[RegionId] {
        match &self.scope {
            Scope::Everywhere => &[],
            Scope::Residents(regions) | Scope::SettingPlace { regions, .. } => regions,
        }
    }

    fn scope_keys(&self) -> Vec<ScopeKey> {
        match &self.scope {
            Scope::Everywhere => vec![ScopeKey::Everywhere],
            Scope::Residents(regions) => regions
                .iter()
                .map(|region| ScopeKey::Residents(region.index()))
                .collect(),
            Scope::SettingPlace { setting, regions } => regions
                .iter()
                .map(|region| ScopeKey::SettingPlace {
                    setting: *setting,
                    region: region.index(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Copy)]
struct Read<'a> {
    now: f64,
    residence: &'a RegionPath,
    setting_places: Option<&'a [RegionPath; MAX_SETTINGS]>,
}

type MatchedEffects<'a> = SmallVec<[&'a Effect; 4]>;

trait ItineraryTable<S: SettingKind> {
    fn accumulate<'a>(
        &'a self,
        context: &Context,
        person: EntityId<S::Entity>,
        read: Read,
        matched: &mut MatchedEffects<'a>,
    );
    fn has_residents(&self) -> bool;
    fn setting_place_mask(&self) -> u8;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

struct PropertyTable<T> {
    entries: HashMap<(ScopeKey, T), (usize, Effect)>,
    everywhere_entries: usize,
    residents_by_level: [usize; MAX_REGION_LEVELS],
    resident_levels: u8,
    setting_place_counts: [[usize; MAX_REGION_LEVELS]; MAX_SETTINGS],
    setting_place_levels: [u8; MAX_SETTINGS],
    place_mask: u8,
}

impl<T: Eq + Hash> PropertyTable<T> {
    fn adjust(&mut self, scope: ScopeKey, level: usize, delta: isize) {
        let bump = |count: &mut usize| *count = count.checked_add_signed(delta).unwrap();
        match scope {
            ScopeKey::Everywhere => bump(&mut self.everywhere_entries),
            ScopeKey::Residents(_) => {
                bump(&mut self.residents_by_level[level]);
                if self.residents_by_level[level] > 0 {
                    self.resident_levels |= 1 << level;
                } else {
                    self.resident_levels &= !(1 << level);
                }
            }
            ScopeKey::SettingPlace { setting, .. } => {
                bump(&mut self.setting_place_counts[setting][level]);
                if self.setting_place_counts[setting][level] > 0 {
                    self.setting_place_levels[setting] |= 1 << level;
                } else {
                    self.setting_place_levels[setting] &= !(1 << level);
                }
                if self.setting_place_levels[setting] != 0 {
                    self.place_mask |= 1 << setting;
                } else {
                    self.place_mask &= !(1 << setting);
                }
            }
        }
    }

    fn insert(&mut self, scope: ScopeKey, level: usize, values: T, effect: Effect) {
        self.adjust(scope, level, 1);
        if let Some((old_level, _)) = self.entries.insert((scope, values), (level, effect)) {
            self.adjust(scope, old_level, -1);
        }
    }

    fn remove(&mut self, scope: ScopeKey, values: T) {
        if let Some((old_level, _)) = self.entries.remove(&(scope, values)) {
            self.adjust(scope, old_level, -1);
        }
    }
}

fn add_effect(
    combined: &mut [[f64; MAX_SETTINGS]; MAX_SETTINGS],
    combined_from_mask: &mut u8,
    effect: &Effect,
) {
    let mut mask = effect.from_mask;
    while mask != 0 {
        let from = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        let bit = 1 << from;
        if *combined_from_mask & bit == 0 {
            combined[from] = effect.redirects[from];
            *combined_from_mask |= bit;
        } else {
            for (dst, &src) in combined[from].iter_mut().zip(&effect.redirects[from]) {
                *dst += src;
            }
        }
    }
}

impl<S: SettingKind, T: PropertyList<S::Entity> + Eq + Hash> ItineraryTable<S>
    for PropertyTable<T>
{
    fn accumulate<'a>(
        &'a self,
        context: &Context,
        person: EntityId<S::Entity>,
        read: Read,
        matched: &mut MatchedEffects<'a>,
    ) {
        if self.place_mask == 0 && self.resident_levels == 0 && self.everywhere_entries == 0 {
            return;
        }
        let values = values_for_entity::<S::Entity, T>(context, person);
        let active_at = |scope: ScopeKey| -> Option<&'a Effect> {
            let (_, effect) = self.entries.get(&(scope, values))?;
            effect.active.contains(&read.now).then_some(effect)
        };
        if let Some(setting_places) = read.setting_places.filter(|_| self.place_mask != 0) {
            let mut matched_place = false;
            let mut mask = self.place_mask;
            while mask != 0 {
                let setting = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let levels = self.setting_place_levels[setting];
                let place = &setting_places[setting];
                for level in (0..MAX_REGION_LEVELS).rev() {
                    if levels & (1 << level) == 0 {
                        continue;
                    }
                    let region = place[level];
                    if region == NO_REGION {
                        continue;
                    }
                    if let Some(effect) = active_at(ScopeKey::SettingPlace { setting, region }) {
                        matched.push(effect);
                        matched_place = true;
                        break;
                    }
                }
            }
            if matched_place {
                return;
            }
        }
        if self.resident_levels != 0 {
            for level in (0..MAX_REGION_LEVELS).rev() {
                if self.resident_levels & (1 << level) == 0 {
                    continue;
                }
                let region = read.residence[level];
                if region == NO_REGION {
                    continue;
                }
                if let Some(effect) = active_at(ScopeKey::Residents(region)) {
                    matched.push(effect);
                    return;
                }
            }
        }
        if self.everywhere_entries > 0 {
            if let Some(effect) = active_at(ScopeKey::Everywhere) {
                matched.push(effect);
            }
        }
    }

    fn has_residents(&self) -> bool {
        self.resident_levels != 0
    }

    fn setting_place_mask(&self) -> u8 {
        self.place_mask
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

struct Table<S: SettingKind> {
    kind: ModifierKey,
    properties: TypeId,
    table: Box<dyn ItineraryTable<S>>,
}

/// Every itinerary modifier set for one setting type `S`.
pub(super) struct ItineraryModifiers<S: SettingKind> {
    tables: Vec<Table<S>>,
    has_residents: bool,
    /// Bit per setting index that has at least one `SettingPlace` entry.
    setting_place_mask: u8,
}

impl<S: SettingKind> Default for ItineraryModifiers<S> {
    fn default() -> Self {
        Self {
            tables: Vec::new(),
            has_residents: false,
            setting_place_mask: 0,
        }
    }
}

impl<S: SettingKind> ItineraryModifiers<S> {
    pub(super) fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    pub(super) fn set<T: PropertyList<S::Entity> + Eq + Hash>(
        &mut self,
        kind: ModifierKey,
        values: T,
        modifier: ItineraryModifier<S>,
        levels: &[usize],
    ) {
        let scope_keys = modifier.scope_keys();
        if scope_keys.is_empty() {
            return;
        }
        let properties = TypeId::of::<T>();
        let position = self
            .tables
            .iter()
            .position(|table| table.kind == kind && table.properties == properties);
        if modifier.effect.is_neutral() {
            let Some(position) = position else {
                return;
            };
            let table = Self::entries::<T>(&mut self.tables[position]);
            for scope in scope_keys {
                table.remove(scope, values);
            }
            if table.entries.is_empty() {
                self.tables.remove(position);
            }
        } else {
            let position = position.unwrap_or_else(|| {
                self.tables.push(Table {
                    kind,
                    properties,
                    table: Box::new(PropertyTable::<T> {
                        entries: HashMap::default(),
                        everywhere_entries: 0,
                        residents_by_level: [0; MAX_REGION_LEVELS],
                        resident_levels: 0,
                        setting_place_counts: [[0; MAX_REGION_LEVELS]; MAX_SETTINGS],
                        setting_place_levels: [0; MAX_SETTINGS],
                        place_mask: 0,
                    }),
                });
                self.tables.len() - 1
            });
            let table = Self::entries::<T>(&mut self.tables[position]);
            for (index, scope) in scope_keys.into_iter().enumerate() {
                let level = levels.get(index).copied().unwrap_or(0);
                table.insert(scope, level, values, modifier.effect.clone());
            }
        }
        self.refresh_flags();
    }

    pub(super) fn clear_kind(&mut self, kind: ModifierKey) {
        let before = self.tables.len();
        self.tables.retain(|table| table.kind != kind);
        if self.tables.len() != before {
            self.refresh_flags();
        }
    }

    fn refresh_flags(&mut self) {
        self.has_residents = false;
        self.setting_place_mask = 0;
        for table in &self.tables {
            self.has_residents |= table.table.has_residents();
            self.setting_place_mask |= table.table.setting_place_mask();
        }
    }

    fn entries<T: PropertyList<S::Entity> + Eq + Hash>(
        table: &mut Table<S>,
    ) -> &mut PropertyTable<T> {
        table
            .table
            .as_any_mut()
            .downcast_mut()
            .expect("itinerary modifier table has the wrong type")
    }

    /// Apply every active itinerary modifier covering `person` now to `base`.
    /// Multiple active modifiers layer by summing their redirect matrices and
    /// normalizing any row whose redirects exceed `1.0`.
    pub(super) fn apply(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        base: Itinerary<S>,
    ) -> Itinerary<S> {
        if self.tables.is_empty() {
            return base;
        }
        let residence = if self.has_residents {
            entity_region_path(context, person)
        } else {
            NO_PATH
        };
        let mut setting_places_storage: Option<[RegionPath; MAX_SETTINGS]> = None;
        let setting_places = if self.setting_place_mask != 0 {
            let places = setting_places_storage.insert([NO_PATH; MAX_SETTINGS]);
            let mut place_mask = self.setting_place_mask;
            while place_mask != 0 {
                let setting = place_mask.trailing_zeros() as usize;
                place_mask &= place_mask - 1;
                let place = region_of_setting(context, person, S::from_index(setting));
                places[setting] = region_path(context, place);
            }
            Some(&*places)
        } else {
            None
        };
        let read = Read {
            now: context.get_current_time(),
            residence: &residence,
            setting_places,
        };
        let mut matched = MatchedEffects::new();
        for table in &self.tables {
            table.table.accumulate(context, person, read, &mut matched);
        }
        match matched.as_slice() {
            [] => base,
            [effect] => apply_redirects(base, &effect.redirects, effect.from_mask),
            effects => {
                let mut combined = [[0.0; MAX_SETTINGS]; MAX_SETTINGS];
                let mut combined_from_mask = 0u8;
                for effect in effects {
                    add_effect(&mut combined, &mut combined_from_mask, effect);
                }
                if combined_from_mask == 0 {
                    base
                } else {
                    apply_redirects(base, &combined, combined_from_mask)
                }
            }
        }
    }
}

fn apply_redirects<S: SettingKind>(
    base: Itinerary<S>,
    redirects: &[[f64; MAX_SETTINGS]; MAX_SETTINGS],
    from_mask: u8,
) -> Itinerary<S> {
    let base_ratios = base.ratios();
    let mut ratios = [0.0; MAX_SETTINGS];
    for (from, &weight) in base_ratios.iter().enumerate() {
        if weight == 0.0 {
            continue;
        }
        if from_mask & (1 << from) == 0 {
            ratios[from] += weight;
            continue;
        }
        let row = &redirects[from];
        let sum: f64 = row.iter().sum();
        if sum <= 1.0 {
            ratios[from] += weight * (1.0 - sum);
            for (to, &share) in row.iter().enumerate() {
                if share > 0.0 {
                    ratios[to] += weight * share;
                }
            }
        } else {
            for (to, &share) in row.iter().enumerate() {
                if share > 0.0 {
                    ratios[to] += weight * (share / sum);
                }
            }
        }
    }
    Itinerary::from_ratios(ratios)
}
