use ixa::prelude::*;
use ixa::trace;

use crate::parameters::ParametersExt;

// ANCHOR: define_property
define_entity!(Person);
define_property!(
    // The type of the property
    enum InfectionStatus {
        S,
        I,
        R,
    },
    // The entity the property is associated with
    Person,
    // The property's default value for newly created `Person` entities
    default_const = InfectionStatus::S
);
// ANCHOR_END: define_property

// ANCHOR: init
/// Populates the "world" with people.
pub fn init(context: &mut Context) {
    trace!("Initializing people");
    let population = context.get_parameters().population;
    for _ in 0..population {
        let _ = context.add_entity(Person).expect("failed to add person");
    }
}
// ANCHOR_END: init
