use clap::Parser;
use ixa::prelude::*;

#[derive(Parser, Debug)]
struct Cli {
    #[command(flatten)]
    ixa: IxaArgs,
    #[arg(short, long)]
    a: u32,
}

fn main() -> Result<(), IxaError> {
    let cli = Cli::parse();
    let mut context = Context::from_args(&cli.ixa)?;
    println!("{}", cli.a);
    context.execute();
    Ok(())
}
