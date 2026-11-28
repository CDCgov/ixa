//! Deprecated entry points that parse the command line and run a setup closure. Use
//! [`IxaArgs`] with [`Context::from_args`] instead.
#![allow(deprecated)]

use clap::{Args, Parser};

use crate::args::IxaArgs;
use crate::context::Context;
use crate::error::IxaError;

#[deprecated(note = "renamed to `IxaArgs`")]
pub type BaseArgs = IxaArgs;

#[derive(Args)]
pub struct PlaceholderCustom {}

#[derive(Parser)]
struct ArgsWithCustom<A: Args> {
    #[command(flatten)]
    ixa: IxaArgs,
    #[command(flatten)]
    custom: A,
}

/// Runs a simulation with the default command line arguments plus those in `A`.
///
/// # Errors
/// Returns an error if config loading or the setup function fails.
/// Invalid command line arguments print an error and exit the process.
#[deprecated(
    note = "flatten `IxaArgs` into a `clap::Parser` struct and call `Context::from_args`; see `ixa::args`"
)]
pub fn run_with_custom_args<A, F>(setup_fn: F) -> Result<Context, Box<dyn std::error::Error>>
where
    A: Args,
    F: Fn(&mut Context, BaseArgs, Option<A>) -> Result<(), IxaError>,
{
    let cli = ArgsWithCustom::<A>::parse();
    let mut context = Context::from_args(&cli.ixa)?;
    setup_fn(&mut context, cli.ixa, Some(cli.custom))?;
    context.execute();
    Ok(context)
}

/// Runs a simulation with the default command line arguments.
///
/// # Errors
/// Returns an error if config loading or the setup function fails.
/// Invalid command line arguments print an error and exit the process.
#[deprecated(
    note = "use `Context::from_args(IxaArgs::parse())`, set up the model, then call `execute()`; see `ixa::args`"
)]
pub fn run_with_args<F>(setup_fn: F) -> Result<Context, Box<dyn std::error::Error>>
where
    F: Fn(&mut Context, BaseArgs, Option<PlaceholderCustom>) -> Result<(), IxaError>,
{
    let args = IxaArgs::parse();
    let mut context = Context::from_args(&args)?;
    setup_fn(&mut context, args, None)?;
    context.execute();
    Ok(context)
}
