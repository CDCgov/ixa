// ANCHOR: imports
use std::fs;
use std::path::PathBuf;

use ixa::prelude::*;
use ixa::trace;
use serde::Deserialize;
// ANCHOR_END: imports

// ANCHOR: parameters
#[derive(Debug, Clone, Deserialize)]
pub struct Parameters {
    pub population: usize,
    pub initial_infections: usize,
    pub infectiousness: f64,
    pub infectious_period: f64,
    pub max_time: f64,
}
// ANCHOR_END: parameters

// ANCHOR: global_property
define_global_property!(ParametersKey, Parameters);
// ANCHOR_END: global_property

// ANCHOR: parameters_ext
pub trait ParametersExt {
    fn get_parameters(&self) -> &Parameters;
}

impl ParametersExt for Context {
    fn get_parameters(&self) -> &Parameters {
        self.get_global_property_value(ParametersKey)
            .expect("parameters have not been loaded")
    }
}
// ANCHOR_END: parameters_ext

// ANCHOR: init
/// Reads `parameters.toml` and stores its values in the `Context`.
pub fn init(context: &mut Context) -> Result<(), IxaError> {
    trace!("Initializing parameters");

    // The file is next to `Cargo.toml`.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("parameters.toml");
    let text = fs::read_to_string(path)?;
    let parameters: Parameters = toml::from_str(&text).expect("failed to parse parameters.toml");

    context.set_global_property_value(ParametersKey, parameters)?;
    Ok(())
}
// ANCHOR_END: init
