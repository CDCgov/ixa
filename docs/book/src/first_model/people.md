# The People Module

Ixa is a framework for developing _agent_-based models. In most of our models,
the agents will represent people. So let's create a module that is responsible
for people and their properties—the data that is attached to each person. Create
a new file in the `src` directory called `people.rs`.

## Defining an Entity and Property

```rust
// people.rs

{{#rustdoc_include ../../models/disease_model/src/people.rs:define_property}}
```

We have to define the `Person` entity before we can associate properties with
it. The `define_entity!(Person)` macro invocation automatically defines the
`Person` type, implements the `Entity` trait for `Person`, and creates the type
alias `PersonId = EntityId\<Person>`, which is the type we can use to represent
specific instances of our entity, a single person, in our simulation.

To each person we will associate a value of the enum (short for “enumeration”)
named `InfectionStatus`. An enum is a way to create a type that can be one of
several predefined values. Here, we have three values:

- **S**: Represents someone who is susceptible to infection.
- **I**: Represents someone who is currently infected.
- **R**: Represents someone who has recovered.

Each value in the enum corresponds to a stage in our simple model. The enum
value for a person's `InfectionStatus` property will refer to an individual’s
health status in our simulation.

## The module's `init()` function

As in the parameters module, the `init()` function sets up whatever the module
needs before the simulation begins. For our `people` module, it inserts people
into the `Context`, as many as the `population` parameter says.

```rust
{{#rustdoc_include ../../models/disease_model/src/people.rs:init}}
```

We use `Person` here to represent a new entity with all default property values–
our one and only `Property` was defined to have a default value of
`InfectionStatus::S` (susceptible), so no additional information is needed.

The `.expect("failed to add person")` method call handles the case where adding
a person could fail. We could intercept that failure if we wanted, but in this
simple case we will just let the program crash with a message about the reason:
"failed to add person".

The `Context::add_entity` method returns an entity ID wrapped in a `Result`,
which the `expect` method unwraps. We can use this ID if we need to refer to
this newly created person. Since we don't need it, we assign the value to the
special "don't care" variable `_` (underscore), which just throws the value
away.

In `src/main.rs`, add `mod people;` next to `mod parameters;`, and
`people::init(&mut context);` after the parameters are initialized.

## Imports

Here is the complete `src/people.rs` file, with its imports:

```rust
{{#rustdoc_include ../../models/disease_model/src/people.rs}}
```
