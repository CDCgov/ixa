//! Modifier kinds, handles, and active-modifier combinators.

use std::any::TypeId;

use crate::{define_data_plugin, Context, ContextBase};

/// What keys a modifier or policy: a type declared with
/// [`define_modifier!`](crate::define_modifier), or a [`ModifierId`] added at
/// run time.
///
/// A declared kind is identified by its type, so an implementation written by
/// hand must be on a type with no data. One with several values would make
/// them all the same modifier, and does not compile:
///
/// ```compile_fail
/// use ixa::core_epi::ModifierKind;
///
/// #[derive(Clone, Copy)]
/// enum Intervention {
///     Mask,
///     Ventilation,
/// }
/// impl ModifierKind for Intervention {}
/// let key = Intervention::Mask.key();
/// ```
pub trait ModifierKind: Copy + 'static {
    #[doc(hidden)]
    fn key(self) -> ModifierKey {
        const {
            assert!(
                std::mem::size_of::<Self>() == 0,
                "a modifier kind must be a type with no data: declare one with define_modifier!"
            );
        }
        ModifierKey(Key::Declared(TypeId::of::<Self>()))
    }
}

/// Identifies a modifier kind, declared or added at run time.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModifierKey(Key);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Declared(TypeId),
    RunTime(u32),
}

/// Handle returned by [`InfectionManager::set_modifier`](crate::core_epi::InfectionManager::set_modifier)
/// identifying that specific per-person installation. Pass it to
/// [`InfectionManager::clear_modifier`](crate::core_epi::InfectionManager::clear_modifier)
/// to remove only that installation without affecting newer replacements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModifierHandle(pub(super) Option<PersonModifierRef>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PersonModifierRef {
    pub(super) model: TypeId,
    pub(super) person: usize,
    pub(super) key: ModifierKey,
    pub(super) generation: u32,
}

impl ModifierHandle {
    pub(super) const EMPTY: Self = Self(None);

    pub(super) fn new<M: 'static>(person: usize, key: ModifierKey, generation: u32) -> Self {
        Self(Some(PersonModifierRef {
            model: TypeId::of::<M>(),
            person,
            key,
            generation,
        }))
    }
}

/// What [`InfectionManager::clear_modifier`](crate::core_epi::InfectionManager::clear_modifier)
/// clears: either all per-person entries of a kind or one [`ModifierHandle`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum ClearModifierTarget {
    Kind(ModifierKey),
    Handle(ModifierHandle),
}

/// What can be passed to
/// [`InfectionManager::clear_modifier`](crate::core_epi::InfectionManager::clear_modifier):
/// a modifier kind (clearing that kind on every person) or a [`ModifierHandle`]
/// (clearing only that installation).
pub trait ClearModifier: Copy + 'static {
    #[doc(hidden)]
    fn clear_modifier_target(self) -> ClearModifierTarget;
}

impl ClearModifier for ModifierHandle {
    fn clear_modifier_target(self) -> ClearModifierTarget {
        ClearModifierTarget::Handle(self)
    }
}

impl<K: ModifierKind> ClearModifier for K {
    fn clear_modifier_target(self) -> ClearModifierTarget {
        ClearModifierTarget::Kind(self.key())
    }
}

/// Handle returned by [`InfectionManager::set_policy`](crate::core_epi::InfectionManager::set_policy)
/// identifying that specific policy installation. Pass it to
/// [`InfectionManager::clear_policy`](crate::core_epi::InfectionManager::clear_policy)
/// to remove only that installation without affecting newer replacements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PolicyHandle(pub(super) Option<PolicyRef>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PolicyRef {
    pub(super) model: TypeId,
    pub(super) key: ModifierKey,
    pub(super) generation: u32,
}

impl PolicyHandle {
    pub(super) const EMPTY: Self = Self(None);

    pub(super) fn new<M: 'static>(key: ModifierKey, generation: u32) -> Self {
        Self(Some(PolicyRef {
            model: TypeId::of::<M>(),
            key,
            generation,
        }))
    }
}

/// What [`InfectionManager::clear_policy`](crate::core_epi::InfectionManager::clear_policy)
/// clears: either a policy kind or one [`PolicyHandle`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum ClearPolicyTarget {
    Kind(ModifierKey),
    Handle(PolicyHandle),
}

/// What can be passed to
/// [`InfectionManager::clear_policy`](crate::core_epi::InfectionManager::clear_policy):
/// a modifier kind or a [`PolicyHandle`].
pub trait ClearPolicy: Copy + 'static {
    #[doc(hidden)]
    fn clear_policy_target(self) -> ClearPolicyTarget;
}

impl ClearPolicy for PolicyHandle {
    fn clear_policy_target(self) -> ClearPolicyTarget {
        ClearPolicyTarget::Handle(self)
    }
}

impl<K: ModifierKind> ClearPolicy for K {
    fn clear_policy_target(self) -> ClearPolicyTarget {
        ClearPolicyTarget::Kind(self.key())
    }
}

/// Declares a modifier kind: a unit type passed by value to the modifier and
/// policy methods of [`InfectionManager`](crate::core_epi::InfectionManager).
///
/// ```
/// ixa::define_modifier!(
///     /// Wearing a mask.
///     pub Mask
/// );
/// let kind = Mask;
/// ```
#[macro_export]
macro_rules! define_modifier {
    ($(#[$attribute:meta])* $vis:vis $name:ident) => {
        $(#[$attribute])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis struct $name;

        impl $crate::core_epi::ModifierKind for $name {}
    };
}

/// A modifier kind added at run time with
/// [`add_modifier_kind`](ModifiersExt::add_modifier_kind), e.g. for an
/// intervention named in a parameters file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModifierId(u32);

impl ModifierKind for ModifierId {
    fn key(self) -> ModifierKey {
        ModifierKey(Key::RunTime(self.0))
    }
}

/// How active modifiers sharing a [`ModifierGroup`] combine when more than one
/// applies to the same attempt. Distinct groups (and ungrouped modifiers)
/// still combine separately (multiplying by default).
#[derive(Clone, Copy, Debug)]
pub enum Combine {
    /// Multiply all active factors in the group.
    Multiply,
    /// Keep the smallest (strictest) active factor in the group.
    Min,
    /// Keep the largest active factor in the group.
    Max,
    /// Keep only entries with the highest `.priority(...)` (ties multiply).
    /// A higher-priority entry with factor `1.0` cancels lower-priority
    /// entries in the same group.
    HighestPriority,
    /// Combine the active factors in the group with a custom function.
    Custom(fn(&[f64]) -> f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[doc(hidden)]
pub struct ModifierGroupKey(TypeId);

#[derive(Clone, Copy, Debug)]
pub(super) struct ModifierGroupSpec {
    pub(super) key: ModifierGroupKey,
    pub(super) combine: Combine,
}

/// A named group of modifiers that share a [`Combine`] rule (for example,
/// masking policies across overlapping jurisdictions). Declared with
/// [`define_modifier_group!`].
pub trait ModifierGroup: Copy + 'static {
    /// How active entries in this group combine.
    fn combine(self) -> Combine;

    #[doc(hidden)]
    fn key(self) -> ModifierGroupKey {
        ModifierGroupKey(TypeId::of::<Self>())
    }
}

/// Declare a modifier group with a [`Combine`] rule (defaulting to
/// [`Combine::HighestPriority`] when omitted).
///
/// Modifiers and policies tagged with `.group(GroupName)` resolve collisions
/// inside that group according to its rule, while separate groups still
/// compose independently.
///
/// ```
/// use ixa::core_epi::prelude::*;
///
/// ixa::define_modifier_group!(
///     /// Regional masking rules; higher priority overrides lower priority.
///     pub Masking,
///     Combine::HighestPriority
/// );
/// ixa::define_modifier_group!(
///     /// Shorthand for `Combine::HighestPriority`.
///     pub WorkFromHome
/// );
/// let _ = Masking.combine();
/// let _ = WorkFromHome.combine();
/// ```
#[macro_export]
macro_rules! define_modifier_group {
    ($(#[$attribute:meta])* $vis:vis $name:ident) => {
        $crate::define_modifier_group!(
            $(#[$attribute])*
            $vis $name,
            $crate::core_epi::Combine::HighestPriority
        );
    };
    ($(#[$attribute:meta])* $vis:vis $name:ident, $combine:expr) => {
        $(#[$attribute])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis struct $name;

        impl $crate::core_epi::ModifierGroup for $name {
            fn combine(self) -> $crate::core_epi::Combine {
                $combine
            }
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ActiveEntryKey {
    Kind(ModifierKey),
    Group(ModifierGroupKey),
}

/// Active modifiers and policies on a person for one read, passed to
/// [`InfectionManager::combine_infectiousness_modifiers`](crate::core_epi::InfectionManager::combine_infectiousness_modifiers)
/// and
/// [`InfectionManager::combine_susceptibility_modifiers`](crate::core_epi::InfectionManager::combine_susceptibility_modifiers).
///
/// Entries belonging to a [`ModifierGroup`] are resolved using the group's
/// [`Combine`] rule before reaching this view and are inspected via
/// [`contains_group`](Self::contains_group) and [`get_group`](Self::get_group).
#[derive(Debug)]
pub struct ActiveModifiers<'a> {
    entries: &'a [(ActiveEntryKey, f64)],
}

impl<'a> ActiveModifiers<'a> {
    #[inline]
    pub(super) fn new(entries: &'a [(ActiveEntryKey, f64)]) -> Self {
        Self { entries }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether any active ungrouped entry has kind `kind`.
    #[inline]
    pub fn contains<K: ModifierKind>(&self, kind: K) -> bool {
        let key = ActiveEntryKey::Kind(kind.key());
        self.entries.iter().any(|&(entry_key, _)| entry_key == key)
    }

    /// Factor of ungrouped `kind`, if active. If both a per-person modifier and
    /// a policy share `kind`, returns their product.
    #[inline]
    pub fn get<K: ModifierKind>(&self, kind: K) -> Option<f64> {
        let key = ActiveEntryKey::Kind(kind.key());
        let mut found = false;
        let mut product = 1.0;
        for &(entry_key, factor) in self.entries {
            if entry_key == key {
                found = true;
                product *= factor;
            }
        }
        found.then_some(product)
    }

    /// Whether any active entry resolved under [`ModifierGroup`] `group`.
    #[inline]
    pub fn contains_group<G: ModifierGroup>(&self, group: G) -> bool {
        let key = ActiveEntryKey::Group(group.key());
        self.entries.iter().any(|&(entry_key, _)| entry_key == key)
    }

    /// Resolved factor of [`ModifierGroup`] `group`, if active.
    #[inline]
    pub fn get_group<G: ModifierGroup>(&self, group: G) -> Option<f64> {
        let key = ActiveEntryKey::Group(group.key());
        self.entries
            .iter()
            .find(|&&(entry_key, _)| entry_key == key)
            .map(|&(_, factor)| factor)
    }

    /// Every active factor.
    #[inline]
    pub fn values(&self) -> impl Iterator<Item = f64> + '_ {
        self.entries.iter().map(|&(_, factor)| factor)
    }

    /// Product of every active factor (`1.0` if empty).
    #[inline]
    pub fn product(&self) -> f64 {
        self.values().product()
    }

    /// Smallest active factor (`1.0` if empty).
    #[inline]
    pub fn min(&self) -> f64 {
        self.values().reduce(f64::min).unwrap_or(1.0)
    }

    /// Largest active factor (`1.0` if empty).
    #[inline]
    pub fn max(&self) -> f64 {
        self.values().reduce(f64::max).unwrap_or(1.0)
    }
}

// The names of the kinds added at run time, by `ModifierId`.
define_data_plugin!(ModifierKindsPlugin, Vec<String>, Vec::new());

/// Modifier kinds added at run time. They share one set of names per
/// context, whichever model uses them.
pub trait ModifiersExt: ContextBase {
    /// Add a kind of modifier called `name`. Kinds can be added at any time.
    ///
    /// ```
    /// use ixa::core_epi::ModifiersExt;
    /// use ixa::prelude::*;
    ///
    /// let mut context = Context::new();
    /// let ventilation = context.add_modifier_kind("ventilation");
    /// assert_eq!(context.modifier_kind_by_name("ventilation"), Some(ventilation));
    /// assert_eq!(context.modifier_name(ventilation), "ventilation");
    /// assert_eq!(context.modifier_kinds(), [ventilation]);
    /// ```
    ///
    /// # Panics
    ///
    /// If the name is taken.
    fn add_modifier_kind(&mut self, name: &str) -> ModifierId {
        assert!(
            self.modifier_kind_by_name(name).is_none(),
            "modifier kind {name} already exists"
        );
        let names = self.get_data_mut(ModifierKindsPlugin);
        let id = ModifierId(u32::try_from(names.len()).expect("too many modifier kinds"));
        names.push(name.to_string());
        id
    }

    /// The kinds added so far, in order.
    fn modifier_kinds(&self) -> Vec<ModifierId> {
        let count = self.get_data(ModifierKindsPlugin).len();
        (0..count as u32).map(ModifierId).collect()
    }

    /// The kind added as `name`, if there is one.
    fn modifier_kind_by_name(&self, name: &str) -> Option<ModifierId> {
        let index = self
            .get_data(ModifierKindsPlugin)
            .iter()
            .position(|existing| existing == name)?;
        Some(ModifierId(index as u32))
    }

    /// The name `modifier` was added with.
    ///
    /// # Panics
    ///
    /// If `modifier` was not added to this context.
    fn modifier_name(&self, modifier: ModifierId) -> &str {
        match self.get_data(ModifierKindsPlugin).get(modifier.0 as usize) {
            Some(name) => name,
            None => panic!("{modifier:?} was not added to this context"),
        }
    }
}

impl ModifiersExt for Context {}
