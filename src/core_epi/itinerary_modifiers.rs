//! Group- and region-scoped modifiers on a person's [`Itinerary`], set with
//! [`set_itinerary_modifier_for`](crate::core_epi::SettingsExt::set_itinerary_modifier_for).

use std::any::{Any, TypeId};
use std::hash::Hash;
use std::marker::PhantomData;
use std::ops::{Bound, RangeBounds};

use crate::core_epi::group_modifiers::parse_time_range;
use crate::core_epi::modifier_kinds::ModifierKey;
use crate::core_epi::regions::{
    entity_region_path, region_path, regions_innermost_first, RegionId, RegionPath, NO_PATH,
};
use crate::core_epi::settings::{region_of_setting, Itinerary, SettingKind, MAX_SETTINGS};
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
    /// Simulation-time window when this entry is active.
    active: (Bound<f64>, Bound<f64>),
}

impl Effect {
    fn is_neutral(&self) -> bool {
        self.redirects
            .iter()
            .all(|row| row.iter().all(|&share| share == 0.0))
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
        self
    }

    /// Limit the modifier to simulation times in `times`.
    ///
    /// # Panics
    ///
    /// If either bound is not finite, or if the start is after the end (or
    /// equal when either bound is excluded).
    #[must_use]
    pub fn during(mut self, times: impl RangeBounds<f64>) -> Self {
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
    setting_places: &'a [RegionPath; MAX_SETTINGS],
}

trait ItineraryTable<S: SettingKind> {
    fn accumulate(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        read: Read,
        combined: &mut [[f64; MAX_SETTINGS]; MAX_SETTINGS],
    ) -> bool;
    fn has_residents(&self) -> bool;
    fn setting_place_mask(&self) -> u8;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

struct PropertyTable<T> {
    entries: HashMap<(ScopeKey, T), Effect>,
    everywhere_entries: usize,
    resident_entries: usize,
    setting_place_counts: [usize; MAX_SETTINGS],
}

impl<T: Eq + Hash> PropertyTable<T> {
    fn adjust(&mut self, scope: ScopeKey, delta: isize) {
        let bump = |count: &mut usize| *count = count.checked_add_signed(delta).unwrap();
        match scope {
            ScopeKey::Everywhere => bump(&mut self.everywhere_entries),
            ScopeKey::Residents(_) => bump(&mut self.resident_entries),
            ScopeKey::SettingPlace { setting, .. } => {
                bump(&mut self.setting_place_counts[setting]);
            }
        }
    }

    fn insert(&mut self, scope: ScopeKey, values: T, effect: Effect) {
        self.adjust(scope, 1);
        if self.entries.insert((scope, values), effect).is_some() {
            self.adjust(scope, -1);
        }
    }

    fn remove(&mut self, scope: ScopeKey, values: T) {
        if self.entries.remove(&(scope, values)).is_some() {
            self.adjust(scope, -1);
        }
    }

    fn setting_place_mask(&self) -> u8 {
        let mut mask = 0u8;
        for (setting, &count) in self.setting_place_counts.iter().enumerate() {
            if count > 0 {
                mask |= 1 << setting;
            }
        }
        mask
    }
}

impl<S: SettingKind, T: PropertyList<S::Entity> + Eq + Hash> ItineraryTable<S>
    for PropertyTable<T>
{
    fn accumulate(
        &self,
        context: &Context,
        person: EntityId<S::Entity>,
        read: Read,
        combined: &mut [[f64; MAX_SETTINGS]; MAX_SETTINGS],
    ) -> bool {
        let place_mask = self.setting_place_mask();
        if place_mask == 0 && self.resident_entries == 0 && self.everywhere_entries == 0 {
            return false;
        }
        let values = values_for_entity::<S::Entity, T>(context, person);
        let active_at = |scope: ScopeKey| -> Option<&[[f64; MAX_SETTINGS]; MAX_SETTINGS]> {
            let effect = self.entries.get(&(scope, values))?;
            effect
                .active
                .contains(&read.now)
                .then_some(&effect.redirects)
        };
        let add = |combined: &mut [[f64; MAX_SETTINGS]; MAX_SETTINGS],
                   redirects: &[[f64; MAX_SETTINGS]; MAX_SETTINGS]| {
            for from in 0..MAX_SETTINGS {
                for to in 0..MAX_SETTINGS {
                    combined[from][to] += redirects[from][to];
                }
            }
        };
        if place_mask != 0 {
            let mut matched_place = false;
            for (setting, place) in read.setting_places.iter().enumerate() {
                if place_mask & (1 << setting) == 0 {
                    continue;
                }
                for region in regions_innermost_first(place) {
                    if let Some(redirects) = active_at(ScopeKey::SettingPlace { setting, region }) {
                        add(combined, redirects);
                        matched_place = true;
                        break;
                    }
                }
            }
            if matched_place {
                return true;
            }
        }
        if self.resident_entries > 0 {
            for region in regions_innermost_first(read.residence) {
                if let Some(redirects) = active_at(ScopeKey::Residents(region)) {
                    add(combined, redirects);
                    return true;
                }
            }
        }
        if self.everywhere_entries > 0 {
            if let Some(redirects) = active_at(ScopeKey::Everywhere) {
                add(combined, redirects);
                return true;
            }
        }
        false
    }

    fn has_residents(&self) -> bool {
        self.resident_entries > 0
    }

    fn setting_place_mask(&self) -> u8 {
        PropertyTable::setting_place_mask(self)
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
                        resident_entries: 0,
                        setting_place_counts: [0; MAX_SETTINGS],
                    }),
                });
                self.tables.len() - 1
            });
            let table = Self::entries::<T>(&mut self.tables[position]);
            for scope in scope_keys {
                table.insert(scope, values, modifier.effect.clone());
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
        let mut setting_places = [NO_PATH; MAX_SETTINGS];
        if self.setting_place_mask != 0 {
            for (setting, slot) in setting_places.iter_mut().enumerate() {
                if self.setting_place_mask & (1 << setting) != 0 {
                    let place = region_of_setting(context, person, S::from_index(setting));
                    *slot = region_path(context, place);
                }
            }
        }
        let read = Read {
            now: context.get_current_time(),
            residence: &residence,
            setting_places: &setting_places,
        };
        let mut combined = [[0.0; MAX_SETTINGS]; MAX_SETTINGS];
        let mut any = false;
        for table in &self.tables {
            any |= table.table.accumulate(context, person, read, &mut combined);
        }
        if !any {
            return base;
        }
        let base_ratios = base.ratios();
        let mut ratios = [0.0; MAX_SETTINGS];
        for (from, &weight) in base_ratios.iter().enumerate() {
            if weight == 0.0 {
                continue;
            }
            let row = &combined[from];
            let sum: f64 = row.iter().sum();
            if sum == 0.0 {
                ratios[from] += weight;
            } else if sum <= 1.0 {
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
}
