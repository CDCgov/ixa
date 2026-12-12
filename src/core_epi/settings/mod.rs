//! Settings: named kinds of place (household, school, ...) whose instances
//! group people, with a density exponent `alpha` per kind and an itinerary per
//! person saying how their time is split across kinds.
//!
//! Contact rates follow full participation symmetry (generalized proportional
//! mixing): each member `i` contributes their effective normalized share
//! `pi_{i, g}` to a group's effective size `P_g = sum_{m in g} pi_{m, g}`,
//! producing pairwise attempt rate `lambda_0 * pi_{i, g} * pi_{j, g} * P_g^(alpha - 1)`.
//! Member `i`'s multiplier in `g` is `(P_g - pi_{i, g}) * P_g^(alpha - 1)`.
//! Define the kind type with [`define_settings!`](crate::define_settings); the
//! rest is [`SettingsExt`]. The `core_epi` topic in the book covers the two
//! ways a [`TransmissionManager`](super::TransmissionManager) can use them.

mod ext;
mod itinerary;
mod sampling;
mod store;

use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;

pub use ext::SettingsExt;
pub(super) use itinerary::UnsubscribeFn;
pub use itinerary::{Itinerary, ItineraryAssignment};
pub(super) use sampling::{sample_setting_and_multiplier, sample_setting_by_rate};
pub use store::SettingsStore;
pub(super) use store::{after_itinerary_property_change, before_itinerary_property_change};

use crate::entity::Entity;
use crate::{define_rng, ContextBase};

define_rng!(CoreEpiSettingsRng);

/// The most kinds one setting type may have.
pub const MAX_SETTINGS: usize = 8;
const _: () = assert!(MAX_SETTINGS <= u8::BITS as usize);

/// A kind of setting (household, school, ...): a value of the type made by
/// [`define_settings!`](crate::define_settings), either declared there or
/// added at run time with [`add_setting_kind`](SettingsExt::add_setting_kind).
pub trait SettingKind: Copy + Eq + Hash + Debug + 'static {
    /// The entity whose members the groups hold, e.g. the model's `Person`.
    type Entity: Entity;

    /// Per-group data stored with each group instance (defaults to `()`).
    type Data: 'static;

    /// Position among the kinds, in the order they were added.
    fn index(self) -> usize;

    #[doc(hidden)]
    fn from_index(index: usize) -> Self;

    #[doc(hidden)]
    fn store<C: ContextBase>(context: &C) -> &SettingsStore<Self>;

    #[doc(hidden)]
    fn store_mut<C: ContextBase>(context: &mut C) -> &mut SettingsStore<Self>;
}

/// Defines the type of an entity's setting kinds and the storage behind it.
/// Kinds listed in braces are constants of the type (`Setting::Household`),
/// named after the identifier or the string given, and need
/// [`set_setting_alpha`](SettingsExt::set_setting_alpha) before their first
/// group. More kinds can be added at run time with
/// [`add_setting_kind`](SettingsExt::add_setting_kind), so they can come from
/// a parameters file.
///
/// ```
/// use ixa::core_epi::SettingsExt;
/// use ixa::prelude::*;
/// define_entity!(Person);
/// ixa::define_settings!(pub Setting for Person { Household, School = "school" });
///
/// let mut context = Context::new();
/// context.set_setting_alpha(Setting::Household, 1.0);
/// let home = context.create_setting_group(Setting::Household, ());
/// assert_eq!(context.setting_name(Setting::School), "school");
/// let church = context.add_setting_kind::<Setting>("church", 0.5);
/// assert_eq!(context.setting_kinds::<Setting>(), [Setting::Household, Setting::School, church]);
/// ```
///
/// Without braces every kind is added at run time:
///
/// ```
/// use ixa::prelude::*;
/// define_entity!(Person);
/// ixa::define_settings!(pub Setting for Person);
/// ```
#[macro_export]
macro_rules! define_settings {
    ($vis:vis $name:ident for $entity:ty) => {
        $crate::define_settings!(@define $vis $name for $entity, (), []);
    };
    ($vis:vis $name:ident for $entity:ty, data = $data:ty) => {
        $crate::define_settings!(@define $vis $name for $entity, $data, []);
    };
    ($vis:vis $name:ident for $entity:ty {
        $($kind:ident $(= $kind_name:literal)?),+ $(,)?
    }) => {
        $crate::define_settings!(
            $vis $name for $entity { $($kind $(= $kind_name)?),+ },
            data = ()
        );
    };
    ($vis:vis $name:ident for $entity:ty {
        $($kind:ident $(= $kind_name:literal)?),+ $(,)?
    }, data = $data:ty) => {
        $crate::define_settings!(
            @define $vis $name for $entity,
            $data,
            [$($crate::__setting_kind_name!($kind $(= $kind_name)?)),+]
        );

        $crate::paste::paste! {
            // Numbers the declared kinds in order.
            #[doc(hidden)]
            #[allow(dead_code, clippy::enum_variant_names)]
            #[repr(u8)]
            enum [<$name KindIndex>] {
                $($kind),+
            }

            #[allow(non_upper_case_globals)]
            impl $name {
                $(
                    #[doc = concat!("The `", stringify!($kind), "` kind.")]
                    pub const $kind: $name = $name([<$name KindIndex>]::$kind as u8);
                )+
            }
        }

        const _: () = assert!(
            [$(stringify!($kind)),+].len() <= $crate::core_epi::settings::MAX_SETTINGS,
            "too many setting kinds declared"
        );
    };
    (@define $vis:vis $name:ident for $entity:ty, $data:ty, [$($kind_name:expr),*]) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis struct $name(u8);

        $crate::paste::paste! {
            $crate::define_data_plugin!(
                [<$name SettingsPlugin>],
                $crate::core_epi::settings::SettingsStore<$name>,
                $crate::core_epi::settings::SettingsStore::with_kinds(&[$($kind_name),*])
            );

            impl $crate::core_epi::settings::SettingKind for $name {
                type Entity = $entity;
                type Data = $data;

                fn index(self) -> usize {
                    self.0 as usize
                }

                fn from_index(index: usize) -> Self {
                    Self(u8::try_from(index).expect("too many setting kinds"))
                }

                fn store<C: $crate::ContextBase>(
                    context: &C,
                ) -> &$crate::core_epi::settings::SettingsStore<Self> {
                    context.get_data([<$name SettingsPlugin>])
                }

                fn store_mut<C: $crate::ContextBase>(
                    context: &mut C,
                ) -> &mut $crate::core_epi::settings::SettingsStore<Self> {
                    context.get_data_mut([<$name SettingsPlugin>])
                }
            }
        }
    };
}

/// The name of a kind declared in [`define_settings!`](crate::define_settings).
#[doc(hidden)]
#[macro_export]
macro_rules! __setting_kind_name {
    ($kind:ident) => {
        stringify!($kind)
    };
    ($kind:ident = $kind_name:literal) => {
        $kind_name
    };
}

/// Compact ID for one instance of a setting kind: a particular household,
/// school, etc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SettingGroupId<S> {
    pub(super) index: u32,
    kind: PhantomData<S>,
}

impl<S> SettingGroupId<S> {
    pub(super) fn new(index: u32) -> Self {
        Self {
            index,
            kind: PhantomData,
        }
    }
}

#[cfg(test)]
pub(in crate::core_epi) mod test_support {
    use super::{SettingGroupId, SettingKind, SettingsExt};
    use crate::core_epi::Combine;
    use crate::prelude::*;
    use crate::{define_modifier, define_modifier_group};

    define_modifier!(pub HomeIsolation);
    define_modifier!(pub Quarantine);
    define_modifier!(pub Hospitalized);
    define_modifier!(pub Weekend);
    define_modifier!(pub StateWfh);
    define_modifier!(pub CountyWfh);
    define_modifier!(pub WfhExemption);
    define_modifier!(pub ChildStayHome);
    define_modifier!(pub CustomItinerary);
    define_modifier_group!(pub WfhGroup);
    define_modifier_group!(pub MinGroup, Combine::Min);

    define_entity!(Person);

    define_property!(
        enum AgeGroup {
            Child,
            Adult,
        },
        Person,
        default_const = AgeGroup::Adult
    );

    define_derived_property!(
        struct IsChild(bool),
        Person,
        [AgeGroup],
        |age| IsChild(age == AgeGroup::Child)
    );

    define_settings!(pub Setting for Person);

    pub(in crate::core_epi) const HOME: Setting = Setting(0);
    pub(in crate::core_epi) const WORK: Setting = Setting(1);
    pub(in crate::core_epi) const COMMUNITY: Setting = Setting(2);

    pub(in crate::core_epi) fn context_with(n: usize) -> (Context, Vec<PersonId>) {
        context_with_work_alpha(n, 0.5)
    }

    pub(in crate::core_epi) fn context_with_work_alpha(
        n: usize,
        work_alpha: f64,
    ) -> (Context, Vec<PersonId>) {
        let mut context = Context::new();
        context.init_random(7);
        assert_eq!(context.add_setting_kind::<Setting>("Home", 1.0), HOME);
        assert_eq!(
            context.add_setting_kind::<Setting>("Work", work_alpha),
            WORK
        );
        assert_eq!(
            context.add_setting_kind::<Setting>("Community", 0.0),
            COMMUNITY
        );
        let people = (0..n)
            .map(|_| context.add_entity(Person).unwrap())
            .collect();
        (context, people)
    }

    pub(in crate::core_epi) fn home_for_all(
        context: &mut Context,
        people: &[PersonId],
    ) -> SettingGroupId<Setting> {
        let home = context.create_setting_group(HOME, ());
        for &person in people {
            context.add_setting_member(home, person);
        }
        home
    }

    pub(in crate::core_epi) fn group_effective_size<S: SettingKind>(
        context: &Context,
        group: SettingGroupId<S>,
    ) -> f64 {
        context.setting_group_effective_size(group)
    }
}
