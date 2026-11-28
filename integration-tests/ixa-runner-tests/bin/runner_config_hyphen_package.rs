use ixa::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct RunnerPropertyType {
    field_int: u32,
}

define_global_property!(RunnerProperty, RunnerPropertyType);

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;
    let property = context
        .get_global_property_value(RunnerProperty)
        .ok_or_else(|| IxaError::PropertyNotSet {
            name: "RunnerProperty".to_string(),
        })?;
    println!("{}", property.field_int);
    context.execute();
    Ok(())
}
