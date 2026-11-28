// ANCHOR: header
mod incidence_report;
mod infection_manager;
mod people;
mod transmission_manager;

use ixa::{info, Context, IxaArgs, IxaError};

static POPULATION: u64 = 100;
static FORCE_OF_INFECTION: f64 = 0.1;
static INFECTION_DURATION: f64 = 10.0;
static MAX_TIME: f64 = 200.0;
// ANCHOR_END: header

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;

    // Cap the run without keeping an otherwise completed simulation alive.
    context.schedule_shutdown(MAX_TIME);
    people::init(&mut context);
    transmission_manager::init(&mut context);
    infection_manager::init(&mut context);
    incidence_report::init(&mut context)?;

    context.execute();
    info!("Simulation finished executing");
    Ok(())
}
