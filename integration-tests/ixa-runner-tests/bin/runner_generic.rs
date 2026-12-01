use ixa::prelude::*;
use ixa::{debug, error, info, trace};

define_entity!(Person);

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;

    let _: PersonId = context.add_entity(Person).unwrap();
    let _: PersonId = context.add_entity(Person).unwrap();
    let _: PersonId = context.add_entity(Person).unwrap();

    trace!("A TRACE message");
    debug!("A DEBUG message");
    info!("An INFO message");
    error!("An ERROR message");

    context.execute();
    Ok(())
}
