use std::time::Duration;

use ixa::execution_stats::{log_execution_statistics, ExecutionStatistics};
use ixa::prelude::*;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;
    log_execution_statistics(&ExecutionStatistics {
        max_memory_usage: 0,
        max_plans_in_flight: 0,
        max_plan_queue_memory_in_use: 0,
        cpu_time: Duration::ZERO,
        wall_time: Duration::from_secs(1),
    });
    context.execute();
    Ok(())
}
