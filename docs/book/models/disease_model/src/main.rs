mod incidence_report;
mod infection;
mod parameters;
mod people;

use ixa::{info, Context, IxaArgs, IxaError};

use crate::parameters::ParametersExt;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;

    parameters::init(&mut context).expect("Failed to load parameters");
    // Cap the run without keeping an otherwise completed simulation alive.
    context.schedule_shutdown(context.get_parameters().max_time);
    people::init(&mut context);
    incidence_report::init(&mut context)?;
    infection::init(&mut context);

    context.execute();
    info!("Simulation finished executing");
    Ok(())
}
