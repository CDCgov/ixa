# Setting Up Your First Model

## Create a new project with Cargo

Let's setup the bare bones skeleton of our first model. First decide where your
Ixa-related code is going to live on your computer. On my computer, that's the
`Code` directory in my `home` folder (or `~` for short). I will use my directory
structure for illustration purposes in this section. Just modify the commands
for wherever you chose to store your models.

Navigate to the directory you have chosen for your models and then use `Cargo`to
initialize a new Rust project called `disease_model`.

```bash
cd ~/Code
cargo new --bin disease_model
```

Cargo creates a directory named `disease_model` with a project skeleton for us.
Open the newly created `disease_model` directory in your favorite IDE, like
[VSCode](https://code.visualstudio.com/) (free) or
[RustRover](https://www.jetbrains.com/rust/).

```bash
🏠 home/
└── 🗂️ Code/
    └── 🗂️ disease_model/
        ├── 🗂️ src/
        │   └── 📄 main.rs
        ├── .gitignore
        └── 📄 Cargo.toml
```

> [!INFO] Source Control
>
> The `.gitignore` file lists all the files and directories you don't want to
> include in source control. For a Rust project you should at least have
> `target` and `Cargo.lock` listed in the `.gitignore`. I also make a habit of
> listing `.vscode` and `.idea`, the directories VS Code and JetBrains
> respectively store IDE project settings.

<!-- markdownlint-disable-next-line MD028 -->

> [!INFO] Cargo
>
> Cargo is Rust's package manager and build system. It is a single tool that
> plays the role of the multiple different tools you would use in other
> languages, such as `pip` and `poetry` in the Python ecosystem. We use Cargo to
>
> - install tools like ripgrep (`cargo install`)
> - initialize new projects (`cargo new` and `cargo init`)
> - add new project dependencies (`cargo add serde`)
> - update dependency versions (`cargo update`)
> - check the project's code for errors (`cargo check`)
> - download and build the correct dependencies with the correct feature flags
>   (`cargo build`)
> - build the project's targets, including examples and tests (`cargo build`)
> - generate documentation (`cargo doc`)
> - run tests and benchmarks (`cargo test`, `cargo bench`)

## Setup Dependencies and `Cargo.toml`

Ixa comes with a convenience script for setting up new Ixa projects. Change
directory to `disease_model/`, the project root, and run this command.

```bash
curl -s https://raw.githubusercontent.com/CDCgov/ixa/main/scripts/setup_new_ixa_project.sh | sh -s
```

The script adds the Ixa library as a project dependency and provides you with a
minimal Ixa program in `src/main.rs`.

### Dependencies

We will depend on a few external libraries in addition to Ixa. The `cargo add`
command makes this easy.

```bash
cargo add anyhow csv rand_distr serde toml
```

### `Cargo.toml`

Cargo stores information about these dependencies in the `Cargo.toml` file. This
file also stores metadata about your project used when publishing your project
to Crates.io. Even though we won't be publishing the crate to Crates.io, it's a
good idea to get into the habit of adding at least the author(s) and a brief
description of the project.

```toml
# Cargo.toml
{{ #rustdoc_include ../../models/disease_model/Cargo.toml}}
```

## Executing the Ixa model

We are almost ready to execute our first model. Edit `src/main.rs` to look like
this:

```rust
// main.rs
{{ #rustdoc_include ../../models/basic/main.rs}}
```

Don't let this code intimidate you—it's really quite simple. The first line says
we want to use symbols from the `ixa` library in the code that follows. In
`main()`, the first thing we do is create a `Context`. A `Context` keeps track
of the state of the world for our model and is the primary way code interacts
with anything in the running model. It is declared `mut` because setting up the
model changes it. We give the random number generators a seed with
`init_random()`, so that every run of the model makes the same random choices.
The only other setup we do is schedule a plan at time 1.0. The plan is a closure
that prints the current simulation time.

> [!INFO] Closures
>
> A _closure_ is a small, self-contained block of code that can be passed around
> and executed later. It can capture and use variables from its surrounding
> environment, which makes it useful for things like callbacks, event handlers,
> or any situation where you want to define some logic on the fly and run it at
> a later time. In simple terms, a closure is like a mini anonymous function.

Finally, we kick off the simulation by calling `context.execute()`. Our model
has a single plan, so `context.execute()` runs it, sees that there is no more
work to do, and returns.

We can build and run our model from the command line using Cargo:

```bash
cargo run
```

## Command Line Arguments

Ixa has a standard set of command line arguments that affect what is output
and where, how much is logged, configuration input, and so forth. They are
listed in [Command Line Usage](../cli-usage.md). Our model will use several of
them, so let's have it accept them. Change `main()` to create the `Context`
from the arguments:

```rust
// main.rs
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

`IxaArgs::parse()` reads the arguments from the command line, and
`Context::from_args()` creates a `Context` with them applied. One of them is
the random seed (`--random-seed`, 0 if not given), so the call to
`init_random()` is gone.

`Context::from_args()` returns an error if, for example, a configuration file
named on the command line cannot be read. The `?` passes such an error on to the
caller, which is why `main()` now returns a `Result`: if there is an error, the
program prints it and exits, and otherwise `main()` ends with `Ok(())`.

A model can add arguments to the standard ones as well: see
[Command Line Arguments](../topics/command-line-arguments.md).

## Enabling Logging

The model doesn't do much yet, and it has no log messages. Ixa itself emits
them as it runs, and we can turn those on to see what is happening inside our
model during development with the following command line argument:

```bash
cargo run -- --log-level trace
```

Later we will add log messages to the model. If you only want to see messages
emitted by `disease_model`, you can specify the module in addition to the log
level:

```bash
cargo run -- --log-level disease_model=trace
```

> [!INFO] Logging
>
> The `trace!`, `info!`, and `error!` logging macros allow us to print messages
> to the console, but they are much more powerful than a simple print statement.
> With log messages, you can:
>
> - Turn log messages on and off as needed.
> - Enable only messages with a specified priority (for example, only warnings
>   or higher).
> - Filter messages to show only those emitted from a specific module, like the
>   `people` module we write later in this chapter.
>
> See the logging documentation for more details.

In the next section we will give our model a file of parameters.
