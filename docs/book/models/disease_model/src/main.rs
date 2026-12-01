mod disease;
mod incidence_report;
mod parameters;
mod people;

use ixa::{error, info, run_with_args, Context};

use crate::parameters::ParametersExt;

fn main() {
    let result = run_with_args(|context: &mut Context, _args, _| {
        parameters::init(context).expect("Failed to load parameters");
        // Cap the run without keeping an otherwise completed simulation alive.
        context.schedule_shutdown(context.get_parameters().max_time);
        people::init(context);
        incidence_report::init(context).expect("Failed to init incidence report");
        disease::init(context);
        Ok(())
    });

    match result {
        Ok(_) => {
            info!("Simulation finished executing");
        }
        Err(e) => {
            error!("Simulation exited with error: {}", e);
        }
    }
}
