//! Modifiers on everyone who shares a set of property values, such as the
//! people who wear a mask, optionally limited to the residents of some
//! regions or to attempts in some regions or kinds of setting.

use std::any::{Any, TypeId};
use std::hash::Hash;
use std::ops::{Bound, RangeBounds};

use smallvec::SmallVec;

use crate::core_epi::modifier_kinds::ModifierKey;
use crate::core_epi::regions::{
    entity_region_path, RegionPath, MAX_REGION_LEVELS, NO_PATH, NO_REGION,
};
use crate::core_epi::transmission_modifier::{
    Attempt, Factor, Limits, Scope, TransmissionModifier,
};
use crate::entity::property_list::{values_for_entity, PropertyList};
use crate::entity::{Entity, EntityId};
use crate::{Context, HashMap};

/// The part of a modifier stored per entry.
struct Factors<E: Entity, D> {
    infectiousness: Option<Factor<E, ()>>,
    susceptibility: Option<Factor<E, D>>,
    limits: Limits,
    /// Simulation-time window when this entry is active.
    active: (Bound<f64>, Bound<f64>),
    /// When it took effect, which its step functions and closures count
    /// from.
    since: f64,
}

impl<E: Entity, D> Clone for Factors<E, D> {
    fn clone(&self) -> Self {
        Self {
            infectiousness: self.infectiousness.clone(),
            susceptibility: self.susceptibility.clone(),
            limits: self.limits,
            active: self.active,
            since: self.since,
        }
    }
}

impl<E: Entity, D> Factors<E, D> {
    fn has_infectiousness(&self) -> bool {
        self.infectiousness
            .as_ref()
            .is_some_and(|factor| !factor.is_neutral())
    }

    fn has_susceptibility(&self) -> bool {
        self.susceptibility
            .as_ref()
            .is_some_and(|factor| !factor.is_neutral())
    }

    fn is_neutral(&self) -> bool {
        !self.has_infectiousness() && !self.has_susceptibility()
    }
}

/// The region part of an entry's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScopeKey {
    Everywhere,
    Residents(u32),
    Places(u32),
}

fn scope_keys(scope: &Scope) -> Vec<ScopeKey> {
    match scope {
        Scope::Everywhere => vec![ScopeKey::Everywhere],
        Scope::Residents(regions) => regions
            .iter()
            .map(|region| ScopeKey::Residents(region.index()))
            .collect(),
        Scope::Places(regions) => regions
            .iter()
            .map(|region| ScopeKey::Places(region.index()))
            .collect(),
    }
}

/// Whether an entry is read per attempt, by the setting and layer methods,
/// and not in the general multipliers and the forecast.
fn is_per_attempt<E: Entity, D>(scope: ScopeKey, factors: &Factors<E, D>) -> bool {
    factors.limits.is_limited() || matches!(scope, ScopeKey::Places(_))
}

/// What a read of the tables is for.
pub(super) struct Read<'a, D> {
    pub(super) side: Side,
    pub(super) now: f64,
    /// The person's region and the regions it is inside.
    pub(super) residence: &'a RegionPath,
    /// `None` reads the entries that are not per attempt.
    pub(super) attempt: Option<Attempt>,
    /// The details of the attempt, for a susceptibility read.
    pub(super) details: Option<&'a D>,
}

/// Summary of which kinds of entries one bucket (general or per-attempt) holds.
#[derive(Clone, Copy, Default)]
struct BucketFlags {
    infectiousness: bool,
    susceptibility: bool,
    residents: bool,
    places: bool,
}

impl BucketFlags {
    fn merge(&mut self, other: Self) {
        self.infectiousness |= other.infectiousness;
        self.susceptibility |= other.susceptibility;
        self.residents |= other.residents;
        self.places |= other.places;
    }

    fn has_side(self, side: Side) -> bool {
        match side {
            Side::Infectiousness => self.infectiousness,
            Side::Susceptibility => self.susceptibility,
        }
    }
}

/// Summary of which kinds of entries a table (or the whole `GroupModifiers`)
/// holds, so hot-path reads can skip tables and region lookups early.
#[derive(Clone, Copy, Default)]
struct TableFlags {
    general: BucketFlags,
    attempt: BucketFlags,
}

impl TableFlags {
    fn merge(&mut self, other: Self) {
        self.general.merge(other.general);
        self.attempt.merge(other.attempt);
    }

    fn bucket(self, is_attempt: bool) -> BucketFlags {
        if is_attempt {
            self.attempt
        } else {
            self.general
        }
    }

    fn matches(self, side: Side, is_attempt: bool) -> bool {
        self.bucket(is_attempt).has_side(side)
    }
}

/// The entries of one kind for one list of properties.
trait GroupTable<E: Entity, D> {
    /// Factor of the most specific active entry covering `person`, if any.
    fn factor(&self, context: &Context, person: EntityId<E>, read: &Read<D>) -> Option<f64>;
    /// Upper bound on the infectiousness factor of anyone, covered or not.
    fn infectiousness_bound(&self) -> f64;
    fn flags(&self) -> TableFlags;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

#[derive(Default)]
struct BucketCounts {
    everywhere: usize,
    residents_by_level: [usize; MAX_REGION_LEVELS],
    places_by_level: [usize; MAX_REGION_LEVELS],
    resident_levels: u8,
    place_levels: u8,
    infectiousness: usize,
    susceptibility: usize,
}

impl BucketCounts {
    fn adjust<E: Entity, D>(
        &mut self,
        scope: ScopeKey,
        level: usize,
        factors: &Factors<E, D>,
        delta: isize,
    ) {
        let bump = |count: &mut usize| *count = count.checked_add_signed(delta).unwrap();
        match scope {
            ScopeKey::Everywhere => bump(&mut self.everywhere),
            ScopeKey::Residents(_) => {
                bump(&mut self.residents_by_level[level]);
                if self.residents_by_level[level] > 0 {
                    self.resident_levels |= 1 << level;
                } else {
                    self.resident_levels &= !(1 << level);
                }
            }
            ScopeKey::Places(_) => {
                bump(&mut self.places_by_level[level]);
                if self.places_by_level[level] > 0 {
                    self.place_levels |= 1 << level;
                } else {
                    self.place_levels &= !(1 << level);
                }
            }
        }
        if factors.has_infectiousness() {
            bump(&mut self.infectiousness);
        }
        if factors.has_susceptibility() {
            bump(&mut self.susceptibility);
        }
    }

    fn flags(&self) -> BucketFlags {
        BucketFlags {
            infectiousness: self.infectiousness > 0,
            susceptibility: self.susceptibility > 0,
            residents: self.resident_levels != 0,
            places: self.place_levels != 0,
        }
    }
}

#[derive(Default)]
struct TableCounts {
    general: BucketCounts,
    attempt: BucketCounts,
}

impl TableCounts {
    fn adjust<E: Entity, D>(
        &mut self,
        scope: ScopeKey,
        level: usize,
        factors: &Factors<E, D>,
        delta: isize,
    ) {
        let bucket = if is_per_attempt(scope, factors) {
            &mut self.attempt
        } else {
            &mut self.general
        };
        bucket.adjust(scope, level, factors, delta);
    }

    fn flags(&self) -> TableFlags {
        TableFlags {
            general: self.general.flags(),
            attempt: self.attempt.flags(),
        }
    }
}

struct PropertyTable<T, E: Entity, D> {
    entries: HashMap<(ScopeKey, T), (usize, Factors<E, D>)>,
    counts: TableCounts,
}

impl<T: Eq + Hash, E: Entity, D> PropertyTable<T, E, D> {
    fn insert(&mut self, scope: ScopeKey, level: usize, values: T, factors: Factors<E, D>) {
        self.counts.adjust(scope, level, &factors, 1);
        if let Some((old_level, old)) = self.entries.insert((scope, values), (level, factors)) {
            self.counts.adjust(scope, old_level, &old, -1);
        }
    }

    fn remove(&mut self, scope: ScopeKey, values: T) {
        if let Some((old_level, old)) = self.entries.remove(&(scope, values)) {
            self.counts.adjust(scope, old_level, &old, -1);
        }
    }
}

impl<E: Entity, D: 'static, T: PropertyList<E> + Eq + Hash> GroupTable<E, D>
    for PropertyTable<T, E, D>
{
    fn factor(&self, context: &Context, person: EntityId<E>, read: &Read<D>) -> Option<f64> {
        let bucket = if read.attempt.is_some() {
            &self.counts.attempt
        } else {
            &self.counts.general
        };
        if bucket.everywhere == 0 && bucket.resident_levels == 0 && bucket.place_levels == 0 {
            return None;
        }
        let values = values_for_entity::<E, T>(context, person);
        let factor_for = |scope: ScopeKey| -> Option<f64> {
            let (_, factors) = self.entries.get(&(scope, values))?;
            let applies = match read.attempt {
                None => !is_per_attempt(scope, factors),
                Some(attempt) => {
                    is_per_attempt(scope, factors) && factors.limits.covers(attempt.through)
                }
            };
            if !applies || !factors.active.contains(&read.now) {
                return None;
            }
            let elapsed = read.now - factors.since;
            match read.side {
                Side::Infectiousness => {
                    let factor = factors.infectiousness.as_ref()?;
                    if factor.is_neutral() {
                        return None;
                    }
                    Some(factor.at(context, person, elapsed, &()))
                }
                Side::Susceptibility => {
                    let factor = factors.susceptibility.as_ref()?;
                    if factor.is_neutral() {
                        return None;
                    }
                    let details = read
                        .details
                        .expect("a susceptibility read carries the details of the attempt");
                    Some(factor.at(context, person, elapsed, details))
                }
            }
        };
        // Most specific active entry wins: place (innermost first), then
        // resident (innermost first), then everywhere. Only probe levels that
        // actually have entries in this table.
        if bucket.place_levels != 0 {
            if let Some(attempt) = read.attempt {
                for level in (0..MAX_REGION_LEVELS).rev() {
                    if bucket.place_levels & (1 << level) == 0 {
                        continue;
                    }
                    let region = attempt.place[level];
                    if region == NO_REGION {
                        continue;
                    }
                    if let Some(factor) = factor_for(ScopeKey::Places(region)) {
                        return Some(factor);
                    }
                }
            }
        }
        if bucket.resident_levels != 0 {
            for level in (0..MAX_REGION_LEVELS).rev() {
                if bucket.resident_levels & (1 << level) == 0 {
                    continue;
                }
                let region = read.residence[level];
                if region == NO_REGION {
                    continue;
                }
                if let Some(factor) = factor_for(ScopeKey::Residents(region)) {
                    return Some(factor);
                }
            }
        }
        if bucket.everywhere > 0 {
            if let Some(factor) = factor_for(ScopeKey::Everywhere) {
                return Some(factor);
            }
        }
        None
    }

    fn infectiousness_bound(&self) -> f64 {
        // At most one entry in this table applies to a person at any time.
        let mut bound: f64 = 1.0;
        for ((scope, _), (_, factors)) in &self.entries {
            // One read per attempt is at most 1 and is not in the forecast.
            if is_per_attempt(*scope, factors) {
                continue;
            }
            if let Some(infectiousness) = &factors.infectiousness {
                bound = bound.max(infectiousness.max());
            }
        }
        bound
    }

    fn flags(&self) -> TableFlags {
        self.counts.flags()
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

struct Table<E: Entity, D> {
    kind: ModifierKey,
    /// The property list type its entries are keyed by.
    properties: TypeId,
    flags: TableFlags,
    table: Box<dyn GroupTable<E, D>>,
}

/// Which factor of an entry a read wants.
#[derive(Clone, Copy)]
pub(super) enum Side {
    Infectiousness,
    Susceptibility,
}

/// Every modifier set by property values, for one model. Tables of one kind
/// with different property lists multiply, like different kinds.
pub(super) struct GroupModifiers<E: Entity, D> {
    tables: Vec<Table<E, D>>,
    flags: TableFlags,
}

impl<E: Entity, D> Default for GroupModifiers<E, D> {
    fn default() -> Self {
        Self {
            tables: Vec::new(),
            flags: TableFlags::default(),
        }
    }
}

impl<E: Entity, D: 'static> GroupModifiers<E, D> {
    /// Set at `now` what `kind` does to people whose properties equal
    /// `values`, per region of `effect` if it names any, replacing earlier
    /// entries. A neutral `effect` removes them. `levels` holds the region
    /// depth of each region `effect` names.
    pub(super) fn set<T: PropertyList<E> + Eq + Hash>(
        &mut self,
        kind: ModifierKey,
        values: T,
        effect: TransmissionModifier<E, D>,
        levels: &[usize],
        now: f64,
    ) {
        assert!(
            !effect.infection_scoped,
            "for_current_infection is for a modifier set on one person, not on a query"
        );
        effect.assert_valid();
        let scope_keys = scope_keys(&effect.scope);
        if scope_keys.is_empty() {
            return;
        }
        let factors = Factors {
            since: effect.effective_from(now),
            infectiousness: effect.infectiousness,
            susceptibility: effect.susceptibility,
            limits: effect.limits,
            active: effect.active,
        };
        let properties = TypeId::of::<T>();
        let position = self
            .tables
            .iter()
            .position(|table| table.kind == kind && table.properties == properties);
        if factors.is_neutral() {
            let Some(position) = position else {
                return;
            };
            let table = Self::entries::<T>(&mut self.tables[position]);
            for scope in scope_keys {
                table.remove(scope, values);
            }
            if table.entries.is_empty() {
                self.tables.remove(position);
            } else {
                self.tables[position].flags = self.tables[position].table.flags();
            }
        } else {
            let position = position.unwrap_or_else(|| {
                self.tables.push(Table {
                    kind,
                    properties,
                    flags: TableFlags::default(),
                    table: Box::new(PropertyTable::<T, E, D> {
                        entries: HashMap::default(),
                        counts: TableCounts::default(),
                    }),
                });
                self.tables.len() - 1
            });
            let table = Self::entries::<T>(&mut self.tables[position]);
            for (index, scope) in scope_keys.into_iter().enumerate() {
                let level = levels.get(index).copied().unwrap_or(0);
                table.insert(scope, level, values, factors.clone());
            }
            self.tables[position].flags = self.tables[position].table.flags();
        }
        self.refresh_flags();
    }

    /// Remove every entry of `kind`, across all property lists and regions.
    pub(super) fn clear_kind(&mut self, kind: ModifierKey) {
        let before = self.tables.len();
        self.tables.retain(|table| table.kind != kind);
        if self.tables.len() != before {
            self.refresh_flags();
        }
    }

    fn refresh_flags(&mut self) {
        self.flags = TableFlags::default();
        for table in &self.tables {
            self.flags.merge(table.flags);
        }
    }

    fn entries<T: PropertyList<E> + Eq + Hash>(
        table: &mut Table<E, D>,
    ) -> &mut PropertyTable<T, E, D> {
        table
            .table
            .as_any_mut()
            .downcast_mut()
            .expect("group modifier table has the wrong type")
    }

    /// Collect `side`'s active `(kind, factor)` pairs on `person` now into
    /// `out`: with an `attempt` those read per attempt that cover it, without
    /// one the others.
    pub(super) fn collect(
        &self,
        context: &Context,
        person: EntityId<E>,
        side: Side,
        attempt: Option<Attempt>,
        details: Option<&D>,
        out: &mut SmallVec<[(ModifierKey, f64); 8]>,
    ) {
        let is_attempt = attempt.is_some();
        if !self.flags.matches(side, is_attempt) {
            return;
        }
        let residence = if self.flags.bucket(is_attempt).residents {
            entity_region_path(context, person)
        } else {
            NO_PATH
        };
        let read = Read {
            side,
            now: context.get_current_time(),
            residence: &residence,
            attempt,
            details,
        };
        for table in &self.tables {
            if !table.flags.matches(side, is_attempt) {
                continue;
            }
            if let Some(factor) = table.table.factor(context, person, &read) {
                out.push((table.kind, factor));
            }
        }
    }

    pub(super) fn has_attempt_modifiers(&self, side: Side) -> bool {
        self.flags.attempt.has_side(side)
    }

    pub(super) fn has_place_entries(&self) -> bool {
        self.flags.attempt.places
    }

    /// Upper bound on the product of the infectiousness factors that are in
    /// the forecast, for anyone at any time.
    pub(super) fn infectiousness_bound(&self) -> f64 {
        if !self.flags.general.infectiousness {
            return 1.0;
        }
        let mut bound = 1.0;
        for table in &self.tables {
            if !table.flags.general.infectiousness {
                continue;
            }
            bound *= table.table.infectiousness_bound();
        }
        bound
    }
}
