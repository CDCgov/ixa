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
```

You should see output like the following:

```text
Current log levels enabled: ERROR
Run ixa_model --help -v to see more options
The current time is 1
━━━━ Execution Summary ━━━━
Wall time:               57us 917ns
```

The model creates its `Context` with `Context::from_args()`, so it accepts
Ixa's standard command line arguments, such as `--log-level` and
`--random-seed`, and configures the `Context` instance accordingly.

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
