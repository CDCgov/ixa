use ixa::prelude::*;
use ixa_example_basic_infection::initialize;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;
    initialize(&mut context);
    context.execute();
    Ok(())
}
