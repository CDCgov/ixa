# Next Steps

We have created several new modules. We need to make sure they are each
initialized with the `Context` before the simulation starts. Below is `main.rs`
in its entirety.

```rust
// main.rs
{{#rustdoc_include ../../models/disease_model/src/main.rs}}
```

The order matters in two places: the parameters are loaded first because every
other module reads them, and the incidence report is initialized before the
infection module so that it is already listening when the first people are
infected.

## Exercises

1. Analyze the data output by the incidence report. Plot the number of people
   with each `InfectionStatus` on the same axis to see how they change over the
   course of the simulation. Are the curves what we expect to see from an SIR
   model?
2. Change `infectiousness` in `parameters.toml` so that the basic reproduction number is 1.5, then 4.
   How do the peak and the final number of people infected change? What happens
   when it is below 1?
3. The outbreak is random: run the model with a different seed
   (`cargo run -- --random-seed 7`) and compare. With only one initial
   infection, how often does the outbreak die out after a handful of cases?
4. Add another property that moderates the risk of infection of the individual.
   (Imagine, for example, that some people wash their hands more frequently.)
   Give a randomly sampled subpopulation that intervention and make those people
   half as likely to be infected by an attempt. _Hint: You will need a new
   parameter, a new person property, and an override of `base_susceptibility()`
   in the `InfectionManager` implementation. See
   [Infections](../topics/core-epi/infections.md)._
