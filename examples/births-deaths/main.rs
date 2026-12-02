use std::path::PathBuf;

use ixa::prelude::*;
use ixa_example_births_deaths::initialize;

fn main() -> Result<(), IxaError> {
    let output_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("births-deaths")
        .join("output");

    let mut context = Context::from_args(IxaArgs::parse())?;
    initialize(&mut context, &output_path);
    context.execute();
    Ok(())
}
