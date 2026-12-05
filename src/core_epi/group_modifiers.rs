//! Modifiers on everyone who shares a set of property values, such as the
//! people who wear a mask, optionally limited to the residents of some
//! regions or to attempts in some regions or kinds of setting.

use std::any::{Any, TypeId};
use std::fmt;
use std::hash::Hash;
use std::ops::{Bound, RangeBounds};
use std::rc::Rc;

use smallvec::SmallVec;

use crate::core_epi::modifier_kinds::ModifierKey;
use crate::core_epi::regions::{
    entity_region_path, RegionId, RegionPath, MAX_REGION_LEVELS, NO_PATH, NO_REGION,
};
use crate::core_epi::settings::SettingKind;
use crate::core_epi::step_fn::StepFn;
use crate::entity::property_list::{values_for_entity, PropertyList};
use crate::entity::{Entity, EntityId};
use crate::network::Network;
use crate::{Context, HashMap};

/// A factor that is a constant or a [`StepFn`] of simulation time. Made from
/// either with `into()`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierValue(Value);

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Constant(f64),
    Steps(StepFn),
}

impl ModifierValue {
    fn at(&self, time: f64) -> f64 {
        match &self.0 {
            Value::Constant(factor) => *factor,
            Value::Steps(steps) => steps.at(time),
        }
    }

    /// The largest value it ever takes.
    fn max(&self) -> f64 {
        match &self.0 {
            Value::Constant(factor) => *factor,
            Value::Steps(steps) => steps.values().fold(f64::NEG_INFINITY, f64::max),
        }
    }

    fn is_neutral(&self) -> bool {
        self.0 == Value::Constant(1.0)
    }

    fn assert_valid(&self, side: &str) {
        let check = |factor: f64| {
            assert!(
                factor.is_finite() && factor >= 0.0,
                "{side} modifier must be finite and non-negative, got {factor}"
            );
        };
        match &self.0 {
            Value::Constant(factor) => check(*factor),
            Value::Steps(steps) => steps.values().for_each(check),
        }
    }
}

impl From<f64> for ModifierValue {
    fn from(factor: f64) -> Self {
        Self(Value::Constant(factor))
    }
}

impl From<StepFn> for ModifierValue {
    fn from(steps: StepFn) -> Self {
        Self(Value::Steps(steps))
    }
}

/// What a modifier set with
/// [`set_modifier_for`](crate::core_epi::InfectionManager::set_modifier_for)
/// does to the people it covers: a factor on their infectiousness and one on
/// their susceptibility, each a constant or a [`StepFn`] of simulation time.
/// It can be limited to the residents of some regions, or to attempts in
/// some regions or kinds of setting.
#[derive(Clone, Debug, PartialEq)]
pub struct TransmissionModifier {
    factors: Factors,
    scope: Scope,
}

/// The part of a modifier stored per entry.
#[derive(Clone, Debug, PartialEq)]
struct Factors {
    infectiousness: ModifierValue,
    susceptibility: ModifierValue,
    /// The setting kind and a bit per setting index it is limited to.
    settings: Option<(TypeId, u8)>,
    /// The network and a bit per layer index of it that it is limited to.
    layers: Option<(TypeId, u64)>,
    /// A further factor on susceptibility from the details of the attempt.
    by_details: Option<DetailsFactor>,
    /// Simulation-time window when this entry is active.
    active: (Bound<f64>, Bound<f64>),
}

type ErasedDetailsFn = dyn Fn(&dyn Any) -> f64;

/// A susceptibility factor computed from the infection details of an
/// attempt, with the details type erased.
#[derive(Clone)]
struct DetailsFactor {
    details: TypeId,
    details_name: &'static str,
    factor: Rc<ErasedDetailsFn>,
}

impl fmt::Debug for DetailsFactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DetailsFactor({})", self.details_name)
    }
}

impl PartialEq for DetailsFactor {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.factor, &other.factor)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Scope {
    Everywhere,
    /// People who live in one of these regions.
    Residents(Vec<RegionId>),
    /// Attempts in a setting group located in one of these regions.
    Places(Vec<RegionId>),
}

/// The region part of an entry's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScopeKey {
    Everywhere,
    Residents(u32),
    Places(u32),
}

impl Default for TransmissionModifier {
    fn default() -> Self {
        Self::new()
    }
}

/// Validates a simulation-time range for `during(...)`.
pub(super) fn parse_time_range(times: impl RangeBounds<f64>) -> (Bound<f64>, Bound<f64>) {
    let start = times.start_bound().cloned();
    let end = times.end_bound().cloned();
    for bound in [start, end] {
        if let Bound::Included(time) | Bound::Excluded(time) = bound {
            assert!(time.is_finite(), "time bound must be finite, got {time}");
        }
    }
    match (start, end) {
        (Bound::Included(start), Bound::Included(end)) => {
            assert!(start <= end, "time range start {start} is after end {end}");
        }
        (
            Bound::Included(start) | Bound::Excluded(start),
            Bound::Included(end) | Bound::Excluded(end),
        ) => {
            assert!(
                start < end,
                "time range start {start} must be before end {end}"
            );
        }
        _ => {}
    }
    (start, end)
}

impl TransmissionModifier {
    /// A modifier that changes nothing. Setting it clears the entry.
    pub fn new() -> Self {
        Self {
            factors: Factors {
                infectiousness: 1.0.into(),
                susceptibility: 1.0.into(),
                settings: None,
                layers: None,
                by_details: None,
                active: (Bound::Unbounded, Bound::Unbounded),
            },
            scope: Scope::Everywhere,
        }
    }

    /// Factor on infectiousness.
    #[must_use]
    pub fn infectiousness(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.factors.infectiousness = factor.into();
        self.factors.infectiousness.assert_valid("infectiousness");
        self
    }

    /// Factor on susceptibility.
    #[must_use]
    pub fn susceptibility(mut self, factor: impl Into<ModifierValue>) -> Self {
        self.factors.susceptibility = factor.into();
        self.factors.susceptibility.assert_valid("susceptibility");
        self
    }

    /// A further factor on susceptibility computed from the
    /// [details](crate::core_epi::InfectionManager::Details) of each
    /// attempt, e.g. protection that depends on the variant. `D` is the
    /// model's details type.
    #[must_use]
    pub fn susceptibility_by<D: 'static>(mut self, factor: impl Fn(&D) -> f64 + 'static) -> Self {
        let erased = move |details: &dyn Any| {
            let details = details
                .downcast_ref::<D>()
                .expect("details checked when the modifier was set");
            let factor = factor(details);
            debug_assert!(
                factor.is_finite() && factor >= 0.0,
                "susceptibility modifier must be finite and non-negative, got {factor}"
            );
            factor
        };
        self.factors.by_details = Some(DetailsFactor {
            details: TypeId::of::<D>(),
            details_name: std::any::type_name::<D>(),
            factor: Rc::new(erased),
        });
        self
    }

    /// Limit the modifier to attempts while simulation time is in `times`
    /// (not time since infection). Outside `times`, both factors and
    /// [`susceptibility_by`](Self::susceptibility_by) evaluate to `1.0`.
    ///
    /// # Panics
    ///
    /// If either bound is not finite, or if the start is after the end (or
    /// equal when either bound is excluded).
    #[must_use]
    pub fn during(mut self, times: impl RangeBounds<f64>) -> Self {
        self.factors.active = parse_time_range(times);
        self
    }

    /// Cover only people whose region, set with
    /// [`set_region`](crate::core_epi::RegionsExt::set_region), is one of
    /// `regions` or inside one. Each region is an entry of its own: setting
    /// the modifier again for one of them replaces that one, and when entries
    /// for nested regions (or everywhere) are both active under the same kind
    /// and property list, the most specific region wins.
    ///
    /// # Panics
    ///
    /// If [`in_regions`](Self::in_regions) was given too.
    #[must_use]
    pub fn for_residents_of(mut self, regions: impl IntoIterator<Item = RegionId>) -> Self {
        assert!(
            !matches!(self.scope, Scope::Places(_)),
            "a modifier is for the residents of regions or for attempts in regions, not both"
        );
        self.scope = Scope::Residents(regions.into_iter().collect());
        self
    }

    /// Limit both factors to attempts in a setting group located, with
    /// [`set_setting_group_region`](crate::core_epi::SettingsExt::set_setting_group_region),
    /// in one of `regions` or inside one. Entries work as for
    /// [`for_residents_of`](Self::for_residents_of), and the model reads
    /// them as for [`in_settings`](Self::in_settings).
    ///
    /// # Panics
    ///
    /// If [`for_residents_of`](Self::for_residents_of) was given too.
    #[must_use]
    pub fn in_regions(mut self, regions: impl IntoIterator<Item = RegionId>) -> Self {
        assert!(
            !matches!(self.scope, Scope::Residents(_)),
            "a modifier is for the residents of regions or for attempts in regions, not both"
        );
        self.scope = Scope::Places(regions.into_iter().collect());
        self
    }

    /// Limit both factors to attempts in `settings`. The model then reads
    /// them itself, see
    /// [`setting_infectiousness_modifier`](crate::core_epi::InfectionManager::setting_infectiousness_modifier).
    #[must_use]
    pub fn in_settings<S: SettingKind>(mut self, settings: impl IntoIterator<Item = S>) -> Self {
        let mut mask = 0u8;
        for setting in settings {
            mask |= 1 << setting.index();
        }
        assert!(mask != 0, "in_settings needs at least one setting");
        self.factors.settings = Some((TypeId::of::<S>(), mask));
        self
    }

    /// Limit both factors to attempts along an edge of `layers` of a
    /// [network](crate::network). The model then reads them itself, see
    /// [`layer_infectiousness_modifier`](crate::core_epi::InfectionManager::layer_infectiousness_modifier).
    /// With [`in_settings`](Self::in_settings) too, it covers attempts in
    /// either.
    ///
    /// # Panics
    ///
    /// If a layer's index is 64 or more.
    #[must_use]
    pub fn in_layers<N: Network>(mut self, layers: impl IntoIterator<Item = N>) -> Self {
        let mut mask = 0u64;
        for layer in layers {
            assert!(
                layer.layer() < 64,
                "in_layers covers a network's first 64 layers"
            );
            mask |= 1 << layer.layer();
        }
        assert!(mask != 0, "in_layers needs at least one layer");
        self.factors.layers = Some((TypeId::of::<N>(), mask));
        self
    }

    /// The regions it names, residents' or attempts'.
    pub(super) fn regions(&self) -> &[RegionId] {
        match &self.scope {
            Scope::Everywhere => &[],
            Scope::Residents(regions) | Scope::Places(regions) => regions,
        }
    }

    fn scope_keys(&self) -> Vec<ScopeKey> {
        match &self.scope {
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

    fn assert_valid(&self) {
        let limited = self.factors.settings.is_some() || self.factors.layers.is_some();
        if limited || matches!(self.scope, Scope::Places(_)) {
            let max = self.factors.infectiousness.max();
            assert!(
                max <= 1.0,
                "an infectiousness modifier limited to settings, layers or attempts in regions \
                 must stay at or below 1, got {max}"
            );
        }
    }
}

impl Factors {
    fn has_infectiousness(&self) -> bool {
        !self.infectiousness.is_neutral()
    }

    fn has_susceptibility(&self) -> bool {
        !self.susceptibility.is_neutral() || self.by_details.is_some()
    }

    fn is_neutral(&self) -> bool {
        !self.has_infectiousness() && !self.has_susceptibility()
    }
}

/// Whether an entry is read per attempt, by the setting and layer methods,
/// and not in the general multipliers and the forecast.
fn is_per_attempt(scope: ScopeKey, factors: &Factors) -> bool {
    factors.settings.is_some() || factors.layers.is_some() || matches!(scope, ScopeKey::Places(_))
}

/// The contact structure an attempt goes through.
#[derive(Clone, Copy)]
pub(super) enum Through {
    /// A setting kind and index.
    Setting(TypeId, usize),
    /// A layer of a network, by index.
    Layer(TypeId, usize),
}

/// Where an attempt happens.
#[derive(Clone, Copy)]
pub(super) struct Attempt {
    pub(super) through: Through,
    /// The region of the setting group or edge and the regions it is
    /// inside.
    pub(super) place: RegionPath,
}

impl Factors {
    /// Whether a per-attempt entry with these limits covers an attempt
    /// through `through`. One with no limit of either sort covers both.
    fn covers(&self, through: Through) -> bool {
        match through {
            Through::Setting(setting_kind, index) => match self.settings {
                Some((limited_to, mask)) => limited_to == setting_kind && mask & (1 << index) != 0,
                None => self.layers.is_none(),
            },
            Through::Layer(network, index) => match self.layers {
                Some((limited_to, mask)) => limited_to == network && mask & (1 << index) != 0,
                None => self.settings.is_none(),
            },
        }
    }
}

/// What a read of the tables is for.
#[derive(Clone, Copy)]
pub(super) struct Read<'a> {
    pub(super) side: Side,
    pub(super) now: f64,
    /// The person's region and the regions it is inside.
    pub(super) residence: &'a RegionPath,
    /// `None` reads the entries that are not per attempt.
    pub(super) attempt: Option<Attempt>,
    /// The details of the attempt, for a susceptibility read.
    pub(super) details: Option<&'a dyn Any>,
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
trait GroupTable<E: Entity> {
    /// Factor of the most specific active entry covering `person`, if any.
    fn factor(&self, context: &Context, person: EntityId<E>, read: Read) -> Option<f64>;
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
    fn adjust(&mut self, scope: ScopeKey, level: usize, factors: &Factors, delta: isize) {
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
    fn adjust(&mut self, scope: ScopeKey, level: usize, factors: &Factors, delta: isize) {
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

struct PropertyTable<T> {
    entries: HashMap<(ScopeKey, T), (usize, Factors)>,
    counts: TableCounts,
}

impl<T: Eq + Hash> PropertyTable<T> {
    fn insert(&mut self, scope: ScopeKey, level: usize, values: T, factors: Factors) {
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

impl<E: Entity, T: PropertyList<E> + Eq + Hash> GroupTable<E> for PropertyTable<T> {
    fn factor(&self, context: &Context, person: EntityId<E>, read: Read) -> Option<f64> {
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
                Some(attempt) => is_per_attempt(scope, factors) && factors.covers(attempt.through),
            };
            if !applies || !factors.active.contains(&read.now) {
                return None;
            }
            match read.side {
                Side::Infectiousness => {
                    if !factors.has_infectiousness() {
                        return None;
                    }
                    Some(factors.infectiousness.at(read.now))
                }
                Side::Susceptibility => {
                    if !factors.has_susceptibility() {
                        return None;
                    }
                    let mut factor = factors.susceptibility.at(read.now);
                    if let (Some(by_details), Some(details)) = (&factors.by_details, read.details) {
                        factor *= (by_details.factor)(details);
                    }
                    Some(factor)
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
            bound = bound.max(factors.infectiousness.max());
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

struct Table<E: Entity> {
    kind: ModifierKey,
    /// The property list type its entries are keyed by.
    properties: TypeId,
    flags: TableFlags,
    table: Box<dyn GroupTable<E>>,
}

/// Which factor of an entry a read wants.
#[derive(Clone, Copy)]
pub(super) enum Side {
    Infectiousness,
    Susceptibility,
}

/// Every modifier set by property values, for one model. Tables of one kind
/// with different property lists multiply, like different kinds.
pub(super) struct GroupModifiers<E: Entity> {
    tables: Vec<Table<E>>,
    flags: TableFlags,
}

impl<E: Entity> Default for GroupModifiers<E> {
    fn default() -> Self {
        Self {
            tables: Vec::new(),
            flags: TableFlags::default(),
        }
    }
}

impl<E: Entity> GroupModifiers<E> {
    /// Set what `kind` does to people whose properties equal `values`, per
    /// region of `effect` if it names any, replacing earlier entries. A
    /// neutral `effect` removes them. `levels` holds the region depth of each
    /// region in `effect.regions()`, and `D` is the model's details type.
    pub(super) fn set<T: PropertyList<E> + Eq + Hash, D: 'static>(
        &mut self,
        kind: ModifierKey,
        values: T,
        effect: TransmissionModifier,
        levels: &[usize],
    ) {
        effect.assert_valid();
        if let Some(by_details) = &effect.factors.by_details {
            assert!(
                by_details.details == TypeId::of::<D>(),
                "susceptibility_by takes the model's infection details, {}, not {}",
                std::any::type_name::<D>(),
                by_details.details_name
            );
        }
        let scope_keys = effect.scope_keys();
        if scope_keys.is_empty() {
            return;
        }
        let properties = TypeId::of::<T>();
        let position = self
            .tables
            .iter()
            .position(|table| table.kind == kind && table.properties == properties);
        if effect.factors.is_neutral() {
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
                    table: Box::new(PropertyTable::<T> {
                        entries: HashMap::default(),
                        counts: TableCounts::default(),
                    }),
                });
                self.tables.len() - 1
            });
            let table = Self::entries::<T>(&mut self.tables[position]);
            for (index, scope) in scope_keys.into_iter().enumerate() {
                let level = levels.get(index).copied().unwrap_or(0);
                table.insert(scope, level, values, effect.factors.clone());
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

    fn entries<T: PropertyList<E> + Eq + Hash>(table: &mut Table<E>) -> &mut PropertyTable<T> {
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
        details: Option<&dyn Any>,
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
            if let Some(factor) = table.table.factor(context, person, read) {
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
