# Transmission

This page covers the transmission loop, contact structure, `Place`,
hybrid settings/network models, and when a transmission loop needs a reforecast.

The snippets use the `Person` entity and `Flu` marker from the
[minimal example](../core-epi.md#a-minimal-example).

## The loop

Each infected person runs a loop of transmission attempt _proposals_, composed
of a forecast step and an evaluation step. Both are defined on
`TransmissionManager` with these defaults:

```rust
fn forecast_total_infectiousness(&self, person: PersonId) -> impl InvertibleRate {
    // The person's base rate function shifted so that t = 0 is now, scaled by
    // their contact bound. Modifier and policy bounds are applied automatically
    // by the loop itself.
    self.majorizing_infectiousness_rate_fn(person)
        .scaled(self.max_contact_multiplier(person)) // default: contact_multiplier(person)
}

fn evaluate_forecast(
    &self,
    person: PersonId,
    forecast: f64,
) -> Option<ContactAttempt<Person, Self::Details, Self::Place>> {
    // Base rate now times the contact multiplier (default 1).
    // Modifiers and policies are applied by the loop after the attempt is returned.
    let total = self.infectiousness_rate(person)? * self.contact_multiplier(person);
    if !self.accept_proposal(person, total, forecast) {
        return None;
    }
    self.sample_contact(person) // default: anyone else, uniformly
}

fn accept_proposal(&self, person: PersonId, total: f64, forecast: f64) -> bool {
    assert!(total <= forecast * (1.0 + BOUND_TOLERANCE));
    total > 0.0
        && (total >= forecast || self.sample_bool(CoreEpiTransmissionRng, total / forecast))
}
```

When a proposal fires:

1. `evaluate_forecast` thins the proposal against `forecast` (the model's base
   rate times contact bound) and returns `Option<ContactAttempt<Entity, Details, Place>>`.
2. The loop evaluates the infector's active infectiousness
   [modifiers and policies](modifiers.md) using `attempt.place` and
   thins against the infector's modifier bound.
3. The loop evaluates the contact's [susceptibility](infections.md#susceptibility)
   (base susceptibility times susceptibility modifiers and policies, using
   `attempt.details` and `attempt.place`).
4. If accepted, `transmit` assigns the contact's rate function and calls
   `on_infected(Some(infector), contact, details, place)`.

Because the loop applies modifiers and policies itself, `forecast_total_infectiousness`
and `evaluate_forecast` leave modifiers out.

The forecast _must_ be an upper bound on the rate evaluated in `evaluate_forecast`.
A forecast that is too low causes `accept_proposal` to panic; see
[When rates rise](#when-rates-rise).

## Contact structure and `Place`

Most models describe contact structure with these `TransmissionManager` methods:

| Method                           | Returns                                                   | Default                                                |
| -------------------------------- | --------------------------------------------------------- | ------------------------------------------------------ |
| `contact_multiplier(person)`     | Current factor applied to `infectiousness_rate`           | `1.0`                                                  |
| `max_contact_multiplier(person)` | Upper bound on `contact_multiplier` until next proposal   | `contact_multiplier(person)`                           |
| `sample_contact(person)`         | `ContactAttempt` carrying contact, details, and place     | Uniformly random other person, with `details_from`     |
| `details_from(person)`           | Infection details passed on by `person`                   | `Details::default()`                                   |

`ContactAttempt<E, D, R>` carries three fields:

- `contact`: the contacted `EntityId<E>`.
- `details`: persistent [infection details](infections.md#infection-details-vs-place)
  (such as a variant, or `()`).
- `place`: an `Option<Self::Place>` describing **how or
  where** this contact attempt happened. Unlike `Details`, `Place` is
  transient: it is passed to modifiers, policies, and `on_infected`, and is not
  stored on `PastInfection`. It does not need to implement `Default`.

Use `ContactAttempt::new(contact, details)` when there is no place,
or `ContactAttempt::at(contact, details, place)` when there
is one.

### Example: network contacts with edge metadata

```rust
define_network!(ContactNet, Person, layers = { Household, Workplace }, data = CountyId);

impl InfectionManager<Flu> for Context {
    type Entity = Person;
    type Details = ();
    type Place = (ContactNet, CountyId);

    // ...
}

impl TransmissionManager<Flu> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        ContactNet::ALL
            .iter()
            .map(|&layer| self.get_degree(layer, person))
            .sum::<usize>() as f64
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (ContactNet, CountyId)>> {
        // Pick a layer and edge, then attach (layer, edge.data) as Place.
        let edge = self.sample_edge(ContactRng, ContactNet::Workplace, person)?;
        Some(ContactAttempt::at(
            edge.neighbor,
            (),
            (ContactNet::Workplace, edge.data),
        ))
    }
}
```

### Example: settings + network hybrid

Because `Place` is a model-defined type, a hybrid model simply uses an
enum covering both contact mechanisms:

```rust
enum HybridPlace {
    Household(CountyId),
    Setting(Setting, SettingGroupId<Setting>),
}

impl InfectionManager<Flu> for Context {
    type Entity = Person;
    type Details = ();
    type Place = HybridPlace;

    // ...
}

impl TransmissionManager<Flu> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        let household_rate = self.get_degree(HouseholdNet::Household, person) as f64;
        household_rate + self.max_setting_multiplier::<Setting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), HybridPlace>> {
        let household_rate = self.get_degree(HouseholdNet::Household, person) as f64;
        let settings_bound = self.max_setting_multiplier::<Setting>(person);
        let max_total = household_rate + settings_bound;
        if max_total <= 0.0 {
            return None;
        }
        let base_rate = self.infectiousness_rate(person)?;

        if self.sample_bool(HybridRng, household_rate / max_total) {
            if !self.accept_proposal(person, base_rate * max_total, forecast) {
                return None;
            }
            let edge = self.sample_edge(HybridRng, HouseholdNet::Household, person)?;
            Some(ContactAttempt::at(
                edge.neighbor,
                (),
                HybridPlace::Household(edge.data),
            ))
        } else {
            let (setting, group) = self.sample_setting::<Setting>(person)?;
            let multiplier = self.setting_member_multiplier(person, group);
            // This branch runs with probability settings_bound / max_total, so
            // thinning by (base_rate * max_total * (multiplier / settings_bound)) / forecast
            // yields exact attempt rate base_rate * share * multiplier.
            let total = base_rate * max_total * (multiplier / settings_bound);
            if !self.accept_proposal(person, total, forecast) {
                return None;
            }
            let contact = self.sample_setting_contact(person, group)?;
            Some(ContactAttempt::at(
                contact,
                (),
                HybridPlace::Setting(setting, group),
            ))
        }
    }
}
```

Any [policy](modifiers.md#policies-set_policy) can then match on `HybridPlace` to apply
rules across households, specific setting groups, zones, or roles using the
same API.

### Overriding the forecast and the evaluation

Override `forecast_total_infectiousness` and `evaluate_forecast` directly when:

- the upper bound is not a constant multiple of the base rate; or
- the rate and the contact depend on the same random draw, as in
  [Changing itineraries or groups](settings.md#using-settings-in-the-loop) or
  the hybrid example above.

Start from the defaults in [The loop](#the-loop) and keep the call to
`accept_proposal`, which thins and validates the bound. `InvertibleRate` is
exported from `ixa::core_epi`.

## When rates rise

After a change that can raise a person's contact rate, reforecast their
transmission loop:

```rust
context.reforecast_transmission(person);
```

This is always safe to call and is a no-op for uninfected people. Call it when:

- a contact restriction ends, or anything else in your `contact_multiplier` or
  forecast increases;
- you use [settings](settings.md) without `max_setting_multiplier` and a
  person's itinerary or group membership changes: reforecast that person and,
  when they join or become active in a group, its current members
  (`setting_group_members`), whose multipliers rise too;
- you use `max_setting_multiplier` and groups gain new members:
  - a person joins a group, or leaves their last list group of a kind that has
    a population group (which returns them to the population group): reforecast
    that person;
  - a group exceeds its previous maximum size: reforecast its current members
    (`setting_group_members`);
  - a person becomes active again in a group via `set_setting_member_active` or
    `clear_itinerary_override`: reforecast that person, since the group may have
    exceeded its previous maximum size while they were inactive.

  A population group requires reforecasting whenever it grows with `alpha > 0`,
  or grows from 1 to 2 members with any `alpha`. If groups only deactivate and
  reactivate existing members, none of these calls are needed.

[Modifiers and policies](modifiers.md) do not require manual reforecasting
(`setup_transmission_loop` handles bound increases automatically), and changes
that only lower a rate never require reforecasting.
