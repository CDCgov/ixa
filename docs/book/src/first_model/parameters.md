# The Parameters Module

In Ixa we organize our models into _modules_ each of which is responsible for a
single aspect of the model.

> [!INFO] Modules
>
> In fact, the code of Ixa itself is organized into modules in just the same way
> models are.

Our first module is responsible for the model's _parameters_: the values that
describe one particular scenario, like how many people there are or how
infectious the disease is. We could write these values directly into the code
wherever they are used, but having "magic numbers" embedded in your code is not
very convenient in practice. What if we want to change a value later? Will we
even be able to find it in all of our source code? Instead we keep every
parameter in one file, separate from the code, and read that file when the model
starts.

## The parameters file

Create a new file named `parameters.toml` in the project root, next to
`Cargo.toml`:

```toml
# parameters.toml
{{#include ../../models/disease_model/parameters.toml}}
```

This is a [TOML](https://toml.io) file, the same format Cargo uses for
`Cargo.toml`. Each line gives a name and a value, and lines starting with `#`
are comments. The basic reproduction number is
`R0 = infectiousness * mean_infectious_period` (here `0.4 * 5.0 = 2.0`), the
average number of infection attempts a person makes while infectious.

## The `Parameters` struct

Create a new file in the `src` directory called `parameters.rs`. In it we
define a struct with one field for each line of the file.

```rust
// parameters.rs
{{#rustdoc_include ../../models/disease_model/src/parameters.rs:parameters}}
```

Deriving `Deserialize` is what lets the `toml` library fill in a `Parameters`
value from the text of our file. The names of the fields have to match the names
in the file, and each value has to have the right type: a file that is missing
`population` or that says `population = "many"` is rejected with an error.

## Storing the parameters in the `Context`

Every part of our model will need to read the parameters, so we store them in
the `Context`, which is passed to all of our code. Data that belongs to the
simulation as a whole, as opposed to an individual person, is called a _global
property_. We define one with the `define_global_property!` macro, giving it a
name and the type of value it holds.

```rust
{{#rustdoc_include ../../models/disease_model/src/parameters.rs:global_property}}
```

To make the parameters convenient to read, we add a method of our own to
`Context`:

```rust
{{#rustdoc_include ../../models/disease_model/src/parameters.rs:parameters_ext}}
```

Now any module that imports `ParametersExt` can write
`context.get_parameters().population`.

> [!INFO] Traits and Extending `Context`
>
> A _trait_ is a named set of methods that a type can implement. Rust lets us
> implement our own traits for types defined elsewhere, which is how we add a
> method to `Context` without modifying Ixa. This is a common pattern in Ixa
> models, and it is how Ixa's own modules add their methods to `Context`. A
> trait's methods are only available where the trait is in scope, so other
> modules need `use crate::parameters::ParametersExt;`.

## The module's `init()` function

While not strictly enforced by Ixa, the general formula for an Ixa module is:

1. "public" data types and functions
2. "private" data types and functions

The `init()` function is how your module will insert any data into the context
and set up whatever initial conditions it requires before the simulation begins.
For our `parameters` module, the `init()` function reads the parameters file and
stores the result in the `Context`.

```rust
{{#rustdoc_include ../../models/disease_model/src/parameters.rs:init}}
```

A lot can go wrong here: the file might not exist, it might not be valid TOML,
or it might be missing a parameter. Each step can return a different error type
(`std::io::Error`, `toml::de::Error`, or `IxaError`). Returning
`anyhow::Result<()>` lets us use the `?` operator on all three to hand any error
back to whoever called `init()` (our `main.rs`, below). See
[Handling Errors](../topics/handling-errors.md) for more on error handling in
Ixa.

> [!INFO] Result and Handling Errors
>
> The Rust `Result\<U, V>` type is an enum used for error handling. It
> represents a value that can either be a successful outcome (`Ok`) containing a
> value of type `U`, or an error (`Err`) containing a value of type `V`. Think
> of it as a built-in way to return and propagate errors without relying on
> exceptions, similar to using “`Either`” types or special error codes in other
> languages.
>
> The `?` operator works with `Result` to simplify error handling. When you
> append `?` to a function call that returns a `Result`, it automatically checks
> if the result is an `Ok` or an `Err`. If it’s `Ok`, the value is extracted; if
> it’s an `Err`, the error is immediately returned from the enclosing function.
> This helps keep your code concise and easy to read by reducing the need for
> explicit error-checking logic.
>
> Because Rust's standard `Result<U, V>` expects a single error type `V`, a
> function whose steps can fail with different error types would normally need a
> custom error enum. The [`anyhow`](https://docs.rs/anyhow) crate avoids that
> boilerplate: `anyhow::Result\<T>` is shorthand for `Result<T, anyhow::Error>`,
> where `anyhow::Error` can wrap any standard error type so `?` works across all
> of them.

## Using the module

Let's revisit `src/main.rs`:

```rust
{{#rustdoc_include ../../models/disease_model/src/main.rs}}
```

This is the complete file, including lines for the modules we have not written
yet. For now, add the ones for `parameters`:

1. `mod parameters;` tells the compiler that the `parameters` module is attached
   to the `main` module (that is, `main.rs`). Your IDE might have added this
   line for you.
2. `parameters::init(&mut context)` initializes the module. It comes first because
   every other module reads the parameters. If it returns an error, for example
   because `parameters.toml` is missing, the `.expect(...)` stops the program
   with a message.
3. `context.schedule_shutdown(...)` caps the simulation time at the `max_time`
   parameter, a good practice that prevents the simulation from running forever
   in case we make a programming error.

## Imports

Turning back to `src/parameters.rs`, your IDE might have been complaining to you
about not being able to find things "in this scope", or, if you are lucky, your
IDE was smart enough to import the symbols you need at the top of the file
automatically. The issue is that the compiler needs to know where externally
defined items are coming from, so we need to have `use` statements at the top of
the file to import those items:

```rust
{{#rustdoc_include ../../models/disease_model/src/parameters.rs:imports}}
```
