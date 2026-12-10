use ixa::prelude::*;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;

    context.add_plan(1.0, |context| {
        println!("The current time is {}", context.get_current_time());
    });

    context.execute();
    Ok(())
}
