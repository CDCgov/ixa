# Command Line Arguments

A model that creates its `Context` with `Context::new()` takes no command line
arguments. Ixa has a standard set, listed in
[Command Line Usage](../cli-usage.md): the random seed, a configuration file,
where reports are written and how much is logged. `IxaArgs` holds them, and a
model accepts them by creating its `Context` with `Context::from_args()`:

```rust
use ixa::prelude::*;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;
    // ...set up the model...
    context.execute();
    Ok(())
}
```

`IxaArgs::parse()` reads the command line. For `--help` or an argument it does
not recognize, it prints a message and exits.

## Adding arguments to a model

`IxaArgs` is an argument struct of the [clap](https://docs.rs/clap) library, so
a model adds arguments by defining a clap parser that includes it. Add clap to
the project first, in the same major version Ixa uses:

```bash
cargo add clap@4 --features derive
```

Then define a struct with a field for each argument of the model, and one
field of type `IxaArgs` marked `#[command(flatten)]`:

```rust
use std::path::PathBuf;

use clap::Parser;
use ixa::prelude::*;

/// A model of disease spread in a synthetic population
#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    ixa: IxaArgs,

    /// Path to the synthetic population file
    #[arg(long)]
    population: PathBuf,

    /// Number of people infected at the start
    #[arg(long, default_value_t = 10)]
    initial_infections: usize,
}

fn main() -> Result<(), IxaError> {
    let cli = Cli::parse();
    let mut context = Context::from_args(&cli.ixa)?;

    load_population(&mut context, &cli.population)?;
    seed_infections(&mut context, cli.initial_infections);

    context.execute();
    Ok(())
}
```

The model now takes its arguments and Ixa's together:

```bash
cargo run -- --population input/people.csv --random-seed 42 --output results
```

A few things to know:

- The doc comments are the help text. `cargo run -- --help` shows the comment on
  `Cli` as the description of the model, followed by every argument, Ixa's
  included.
- An argument with no default, like `--population` above, is required: the
  model exits with a message if it is missing. Use an `Option` or a default
  value for one that can be left out.
- `Context::from_args()` takes the arguments by reference or by value. Passing
  `&cli.ixa` leaves them readable afterwards, for example `cli.ixa.random_seed`
  or `cli.ixa.config`.
- Ixa uses the short flags `-r`, `-c`, `-o`, `-f`, `-l` and `-v`, the long names
  in [Command Line Usage](../cli-usage.md), and the field names `random_seed`,
  `config`, `output_dir`, `file_prefix`, `force_overwrite`, `log_level`,
  `verbose`, `warn`, `debug`, `trace` and `no_stats`. An argument of the model
  must not reuse any of them. clap reports a clash when the model starts, but
  only in a debug build: a release build quietly gives the value to one of the
  two arguments. The test below catches a clash in any build of the tests.

See the [clap documentation](https://docs.rs/clap/latest/clap/_derive/index.html)
for everything an argument can do: value lists, environment variables,
subcommands and so on.

## In tests

Nothing here needs a real command line. A test can build the arguments
directly, or parse a list of strings:

```rust
#[test]
fn seed_comes_from_the_arguments() {
    let args = IxaArgs {
        random_seed: 42,
        ..Default::default()
    };
    let context = Context::from_args(args).unwrap();
    // ...
}

#[test]
fn population_path_is_read() {
    let cli = Cli::parse_from(["model", "--population", "people.csv"]);
    assert_eq!(cli.population, PathBuf::from("people.csv"));
}

#[test]
fn arguments_do_not_clash() {
    use clap::CommandFactory;
    Cli::command().debug_assert();
}
```

Log levels belong to the whole process, not to one `Context`, and every call to
`Context::from_args()` sets them (to errors only, unless the arguments ask for
more). A test that passes `verbose` or `log_level` therefore changes logging for
tests running at the same time.

## Moving from `run_with_args()`

Earlier versions of Ixa parsed the command line inside `run_with_args()` or
`run_with_custom_args()`, which took the model's setup as a closure. Both have
been removed. A model that calls

```rust
run_with_args(|context, _args, _| {
    initialize(context);
    Ok(())
})
.unwrap();
```

becomes

```rust
let mut context = Context::from_args(IxaArgs::parse())?;
initialize(&mut context);
context.execute();
```

and one that calls `run_with_custom_args()` moves its custom struct's fields
into a parser struct as shown above, deriving `Parser` where it derived `Args`.
`BaseArgs` is now named `IxaArgs`.

The `args` section of a configuration file, which the runner functions merged
with the command line, is gone. A configuration file passed with `--config`
holds only global properties, and one that still has an `args` section is an
error: move those values to the command line and remove the section.
