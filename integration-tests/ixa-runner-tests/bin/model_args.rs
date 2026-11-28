use clap::Parser;
use ixa::prelude::*;

/// A model that adds an option
#[derive(Parser, Debug)]
struct Cli {
    #[command(flatten)]
    ixa: IxaArgs,
    /// The option the model adds
    #[arg(short, long, default_value_t = 0)]
    a: u32,
}

fn main() -> Result<(), IxaError> {
    let cli = Cli::parse();
    let mut context = Context::from_args(&cli.ixa)?;
    println!("seed={} a={}", cli.ixa.random_seed, cli.a);
    context.execute();
    Ok(())
}
