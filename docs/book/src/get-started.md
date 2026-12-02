# Get Started

If you are new to Rust, we suggest taking some time to learn the parts of Rust
that are most useful for Ixa development. We've compiled some resources
[in rust-resources.md](appendix_rust/rust-resources.md).

Execute the following commands to create a new Rust project called `ixa_model`.

```bash
cargo new --bin ixa_model

cd ixa_model
```

Use Ixa's new project setup script to setup the project for Ixa.

```bash
curl -s https://raw.githubusercontent.com/CDCgov/ixa/main/scripts/setup_new_ixa_project.sh | sh -s
```

Open `src/main.rs` in your favorite editor or IDE to verify the model looks like
the following:

```rust
{{#rustdoc_include ../models/basic/main.rs}}
```

To run the model:

```bash
cargo run
# The current time is 1
```

The model takes no command line arguments yet. To accept Ixa's standard ones,
such as `--log-level` and `--random-seed` (which replaces the call to
`init_random()`), create the `Context` from them:

```rust
use ixa::prelude::*;

fn main() -> Result<(), IxaError> {
    let mut context = Context::from_args(IxaArgs::parse())?;

    context.add_plan(1.0, |context| {
        println!("The current time is {}", context.get_current_time());
    });

    context.execute();
    Ok(())
}
```

Then, to run with logging enabled globally:

```bash
cargo run -- --log-level=trace
```

To run with logging enabled for just `ixa_model`:

```bash
cargo run -- --log-level ixa_model=trace
```

See [Command Line Arguments](topics/command-line-arguments.md) for more,
including how to add arguments to a model.
