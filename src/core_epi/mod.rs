//! Common epidemiological modeling components.
//!
//! Model-agnostic building blocks for transmission models:
//! - [`rate`]: the [`InvertibleRate`] interface, combinators, and concrete rate
//!   functions.
//! - [`infection_manager`]: per-person rate assignment, storage, per-person
//!   modifiers, and population or place-based policies.
//! - [`modifier_kinds`]: the kinds and handles that key modifiers and policies.
//! - [`transmission_modifier`]: builder for infectiousness and susceptibility
//!   modifiers and policies.
//! - [`itinerary_modifier`]: composable builder for per-person and population
//!   itinerary modifiers and policies.
//! - [`transmission_manager`]: the continuous-time NHPP transmission loop and
//!   its forecast contract.
//! - [`settings`]: contact groups with per-group data, weighted memberships,
//!   itineraries, and participation-symmetric mixing.
//! - [`StepFn`]: piecewise-constant modifier factors.
//!
//! `use ixa::core_epi::prelude::*;` brings in everything a model needs, the
//! macros included.

pub mod infection_manager;
pub mod itinerary_modifier;
pub mod modifier_kinds;
pub mod prelude;
pub mod rate;
pub mod settings;
pub mod step_fn;
pub mod transmission_manager;
pub mod transmission_modifier;

pub use infection_manager::{
    InfectionManager, InfectiousnessAssignedEvent, PastInfection, RateAssignment,
    TransmissibilityExt,
};
pub use itinerary_modifier::{
    ClearItineraryPolicy, ItineraryModifier, ItineraryModifierHandle, ItineraryPolicyHandle,
};
pub use modifier_kinds::{
    ActiveModifiers, ClearPolicy, Combine, ModifierGroup, ModifierHandle, ModifierId, ModifierKind,
    ModifiersExt, PolicyHandle,
};
pub use rate::{
    AnyInfectionRate, ConstantRateFn, EmpiricalRateFn, InvertibleRate, TransformedInvertibleRateFn,
};
pub use settings::{
    Itinerary, ItineraryAssignment, SettingGroupId, SettingKind, SettingsExt, MAX_SETTINGS,
};
pub use step_fn::StepFn;
pub use transmission_manager::{ContactAttempt, TransmissionManager};
pub use transmission_modifier::{ClockTimeRange, ModifierValue, TransmissionModifier};
