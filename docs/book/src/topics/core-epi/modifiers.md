# Modifiers

Modifiers scale a person's infectiousness or susceptibility. Each modifier has
a _kind_: setting a modifier of the same kind replaces the previous value, while
modifiers of different kinds multiply. See `examples/core-epi-antiviral` for an
antiviral intervention example.

A modifier is set either on one person, or on everyone with given property
values, optionally limited to regions and settings
([modifiers by property, region and setting](#modifiers-by-property-region-and-setting)).

## Modifier kinds

`define_modifier!` declares a kind, which is passed by value to the methods
below. Each module of a model can declare its own:

```rust
use ixa::core_epi::prelude::*;

define_modifier!(pub Mask);
```

A kind can also be added at run time, for an intervention named in a parameters
file. `add_modifier_kind` returns a `ModifierId`, which the same methods accept:

```rust
// `interventions` holds a name and a factor each, e.g. ("ventilation", 0.8).
for (name, factor) in interventions {
    let kind = context.add_modifier_kind(&name);
    context.set_modifier_for(
        with!(Person),
        kind,
        TransmissionModifier::new().infectiousness(factor),
    );
}

// Later, by name.
let ventilation = context.modifier_kind_by_name("ventilation").unwrap();
context.clear_modifier(ventilation);
```

`modifier_kinds()` lists the kinds added at run time and `modifier_name(kind)`
gives the name of one. Their names are shared by the whole context and adding
a name twice panics, so add each kind in one place and look it up elsewhere
with `modifier_kind_by_name`. Declared kinds have no name to collide with.

A kind keys each sort of modifier separately: one kind can have a person's own
infectiousness modifier, their own susceptibility modifier, and
[modifiers by property](#modifiers-by-property-region-and-setting). All of them
multiply, and each is removed or cleared by its own call.

## Setting a modifier

`set_infectiousness_modifier` and `set_susceptibility_modifier` take effect
immediately and persist until the matching `remove_` call, across any number of
infections. They can be set before the person is ever infected.

```rust
define_modifier!(Mask);
define_modifier!(Vaccine);

// Halves this person's infectiousness until removed.
context.set_infectiousness_modifier(person, Mask, 0.5);

// Halves this person's susceptibility until removed.
context.set_susceptibility_modifier(person, Vaccine, 0.5);

context.remove_infectiousness_modifier(person, Mask);
```

A factor can be any finite non-negative number, provided the resulting
[susceptibility](infections.md#susceptibility) does not exceed `1.0`.

## Scheduling a modifier

The `schedule_` methods apply a modifier at a start time and optionally remove
it at an end time. A schedule does not keep the simulation running: if nothing
else is planned before its start or end, the simulation ends first.

```rust
define_modifier!(Antiviral);
define_modifier!(Vaccine);

// Scales infectiousness to 25% from one day in, for the rest of the infection.
let now = context.get_current_time();
context.schedule_infectiousness_modifier(person, Antiviral, 0.25, now + 1.0, None);

// Halves susceptibility from day 14 to day 194.
context.schedule_susceptibility_modifier(person, Vaccine, 0.5, 14.0, Some(194.0));
```

For both infectiousness and susceptibility:

- If two scheduled modifiers of the same kind overlap, the more recently
  scheduled one takes precedence.
- A scheduled modifier multiplies with a modifier of the same kind set directly.
- The matching `remove_` call removes both, and cancels any schedule of that
  kind that has not started yet.

A scheduled infectiousness modifier is scoped to the person's current infection
(like a treatment): it starts only if they are still infectious with that
infection, ends if they are infected again, and does nothing for someone never
infected. A scheduled susceptibility modifier is scoped to the person, so it
survives reinfection.

## Raising infectiousness

An infectiousness factor can be above `1.0`. The transmission loop automatically
reforecasts when a person's modifier increases.

```rust
define_modifier!(Coughing);

// Triples this person's infectiousness while they have a cough.
context.set_infectiousness_modifier(person, Coughing, 3.0);
```

If your model does not use `setup_transmission_loop`, you must
[reforecast](transmission.md#when-rates-rise) manually.

## Factors that change over time

The `set_*_fn` methods accept a closure evaluated on every read with the
context, the person, and the time elapsed since the modifier was set.
Susceptibility closures also receive the attempt's
[details](infections.md#infection-details):

```rust
// Protection that wanes linearly over 180 days.
context.set_susceptibility_modifier_fn(person, Vaccine, |_context, _person, elapsed, _details| {
    (0.5 + 0.5 * elapsed / 180.0).min(1.0)
});
```

`StepFn` represents a piecewise-constant factor:

```rust
// 80% protection for 90 days, then 50%.
let protection = StepFn::new(0.2).step_at(90.0, 0.5);
context.set_susceptibility_modifier_fn(person, Vaccine, move |_context, _person, elapsed, _details| {
    protection.at(elapsed)
});
```

For a factor that follows the course of the infection, read
`time_since_infection(person)` in the closure (`None` if never infected).

An infectiousness closure must return values in `[0, 1]` because the loop cannot
detect when it increases. If it can exceed `1.0`, declare an upper bound
instead:

```rust
// A cough that worsens over two days, to three times the usual rate.
context.set_infectiousness_modifier_fn_with_max(person, Coughing, 3.0, |_context, _person, elapsed| {
    (1.0 + elapsed).min(3.0)
});
```

The person is forecast at that maximum throughout, so a loose bound causes more
rejected proposals. If changes occur at known times, scheduling plain
`set_infectiousness_modifier` calls is more efficient.

## Modifiers by property, region and setting

`set_modifier_for` sets a modifier on everyone whose properties have given
values, in one call and with no pass over the people it covers. Who is covered
is read from their properties at every attempt, so it follows a person whose
values change. See `examples/core-epi-geography` for a complete model.

```rust
define_modifier!(MaskMandate);
define_property!(struct WearsMask(bool), Person, default_const = WearsMask(false));

// Everyone who wears a mask: 40% as infectious, 60% as susceptible.
context.set_modifier_for(
    with!(Person, WearsMask(true)),
    MaskMandate,
    TransmissionModifier::new()
        .infectiousness(0.4)
        .susceptibility(0.6),
);
```

The target is a `with!` query: one or more property values, or `with!(Person)`
for everyone. A `TransmissionModifier` holds a factor for each side; one left
out is `1.0`.

Setting the same kind again for the same values replaces the entry, and
setting a `TransmissionModifier` with no factors clears that single entry.
`clear_modifier` clears every entry of a kind at once, across all targets and
regions, without affecting per-person modifiers:

```rust
// Clear one entry.
context.set_modifier_for(with!(Person, WearsMask(true)), MaskMandate, TransmissionModifier::new());

// Clear every entry of the kind.
context.clear_modifier(MaskMandate);
```

Entries of one kind for different lists of properties multiply, as different
kinds do. The order of the properties is part of the list:
`with!(Person, A(..), B(..))` and `with!(Person, B(..), A(..))` are separate
entries, so write each list one way.

A factor that varies smoothly, or depends on something that is not a property
value, does not fit an entry. Put a population-wide one such as seasonal
forcing in
[`contact_multiplier`](transmission.md#contact-structure), and one on
susceptibility in [`base_susceptibility`](infections.md#susceptibility).

### Factors over time

`during` limits a modifier to a simulation-time window (not time since
infection), covering infectiousness, susceptibility and `susceptibility_by`
together:

```rust
// Active from day 10 until day 60.
context.set_modifier_for(
    with!(Person, WearsMask(true)),
    MaskMandate,
    TransmissionModifier::new()
        .infectiousness(0.4)
        .susceptibility(0.6)
        .during(10.0..60.0),
);
```

Open-ended ranges (`10.0..`, `..60.0`) and inclusive bounds (`10.0..=60.0`) are
accepted too.

For a factor that changes across several stages, pass a `StepFn` of simulation
time (not of the time since the call):

```rust
// A mandate from day 10, relaxed at day 40 and lifted at day 70.
context.set_modifier_for(
    with!(Person, WearsMask(true)),
    MaskMandate,
    TransmissionModifier::new()
        .infectiousness(StepFn::new(1.0).step_at(10.0, 0.4).step_at(40.0, 0.7).step_at(70.0, 1.0)),
);
```

An intervention whose start is not known ahead, such as one triggered by a
case count, can either set a `during` window when it starts or be cleared by a
plan (`add_passive_plan` + `clear_modifier`) when it ends.

### Susceptibility by infection details

`susceptibility_by` adds a factor computed from the
[details](infections.md#infection-details) of each attempt, here a
[variant](infections.md#variants). It multiplies with the `susceptibility`
factor:

```rust
// Masks protect the wearer less against the escape variant.
context.set_modifier_for(
    with!(Person, Masked(true)),
    Masking,
    TransmissionModifier::new().susceptibility_by(|variant: &Variant| match variant {
        Variant::Original => 0.6,
        Variant::Escape => 0.8,
    }),
);
```

The closure's argument must be the model's `Details` type; another type panics
when the modifier is set.

### Residents of a region

`for_residents_of` limits a modifier to people who live in one of the
[regions](regions.md) named, or in a region inside one:

```rust
context.set_modifier_for(
    with!(Person, WearsMask(true)),
    MaskMandate,
    TransmissionModifier::new()
        .infectiousness(0.4)
        .for_residents_of([marion, lake]),
);
```

Each region is an entry of its own. Setting the modifier again for one of them
replaces only that one, and clearing names the regions to clear (or use
`clear_modifier` to clear the whole kind). When entries for nested regions or
for everyone are both active under the same kind and property list, the most
specific region wins (county beats state, state beats everywhere); entries of
different kinds still multiply.

### Settings and places

`in_settings` limits a modifier to attempts in some kinds of
[setting](settings.md), and `in_regions` to attempts in a setting group located
in some regions. They combine with each other, and `in_settings` combines with
`for_residents_of`:

```rust
// Residents of the county who wear a mask, outside the household.
TransmissionModifier::new()
    .infectiousness(0.4)
    .susceptibility(0.6)
    .for_residents_of([marion])
    .in_settings([Setting::School, Setting::Workplace, Setting::Community]);

// Everyone in a school located in the county, wherever they live.
TransmissionModifier::new()
    .infectiousness(0.5)
    .in_settings([Setting::School])
    .in_regions([marion]);
```

A modifier cannot name both the residents of regions and attempts in regions.
When separate entries under the same kind and property list are active on a
per-attempt read, the most specific scope wins: `in_regions` (innermost region
first) beats `for_residents_of` (innermost region first), which beats an
unscoped entry. `in_settings` and `in_layers` filter an entry rather than
keying it: setting the same kind, target and region again with different
settings or layers replaces the entry. Use separate modifier kinds for
different factors in different settings or layers. In a network model,
`in_layers` plays the part of `in_settings`; see
[network layers and edges](#network-layers-and-edges).

These modifiers depend on where an attempt happens, which only the model's
[`evaluate_forecast`](settings.md#using-settings-in-the-loop) knows. They are
not part of `infectiousness_multiplier` or `susceptibility_multiplier`: the
model reads them with the setting it drew. A model that sets one and does not
read it gets no effect from it.

The infector's side goes into the total given to `accept_proposal`:

```rust
let setting = self.sample_setting::<Setting>(person)?;
let total = self.intrinsic_infectiousness(person)?
    * self.setting_multiplier(person, setting)
    * self.setting_infectiousness_modifier(person, setting);
if !self.accept_proposal(person, total, forecast) {
    return None;
}
```

The contact's side goes into `base_susceptibility`, with the setting carried in
the [infection details](infections.md#infection-details):

```rust
fn base_susceptibility(&self, person: PersonId, _infector: Option<PersonId>, details: &Option<Setting>) -> f64 {
    if self.infection_time(person).is_some() {
        return 0.0;
    }
    match details {
        Some(setting) => self.setting_susceptibility_modifier(person, *setting, details),
        None => 1.0,
    }
}
```

Because they are applied after the forecast, their infectiousness factor must
stay at or below `1.0`; setting a larger one panics.

### Network layers and edges

In a model whose contacts are a [network](../networks.md), `in_layers` limits a
modifier to attempts along edges of some layers, and `in_regions` to edges
[located](regions.md#placing-network-edges) in some regions:

```rust
// Mask wearers, on workplace ties located in the county.
TransmissionModifier::new()
    .infectiousness(0.4)
    .susceptibility(0.6)
    .in_layers([Contact::Workplace])
    .in_regions([marion]);

// Residents of the county, on their school ties wherever the school is.
TransmissionModifier::new()
    .infectiousness(0.5)
    .for_residents_of([marion])
    .in_layers([Contact::School]);
```

The model reads them with the layer of the edge it drew and the region the
edge is located in, `None` if it has none. The infector's side goes into the
total given to `accept_proposal`, the contact's into `base_susceptibility`:

```rust
let edge = self.sample_edge(ContactRng, Contact::Workplace, person)?;
let total = self.intrinsic_infectiousness(person)?
    * self.contact_multiplier(person)
    * self.layer_infectiousness_modifier(person, Contact::Workplace, Some(edge.data));

// In `base_susceptibility`, with the layer and region carried in the details.
self.layer_susceptibility_modifier(person, layer, Some(county), details)
```

A modifier with `in_regions` and neither `in_settings` nor `in_layers` covers
attempts of both sorts in those regions. One with both covers attempts in
either list. `in_layers` takes layers of one network, among its first 64.

### Factors above one

An infectiousness factor above `1.0` that is not limited to settings, layers or
places raises the forecast of everyone, covered or not, since who is covered can
change with a property. A `StepFn` is forecast at its largest value throughout.
For a short or narrow increase, a
[per-person modifier](#raising-infectiousness) costs fewer rejected proposals.

## Custom combination rules

By default, active modifiers of different kinds multiply (both a person's own
modifiers and group modifiers). To combine them another way, override
`combine_infectiousness_modifiers` or `combine_susceptibility_modifiers` on
`InfectionManager`. Each method is called only when at least one modifier is
active on `person`.

### Strictest wins

```rust
fn combine_susceptibility_modifiers(
    &self,
    _person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    active.min()
}
```

### Additive reductions

For example, `0.7` and `0.6` give 30% + 40% = 70% reduction (`0.3`), clamped at
`0.0`:

```rust
fn combine_infectiousness_modifiers(
    &self,
    _person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    active.additive_reduction()
}
```

### One modifier cancelling another

For example, `Quarantine` cancels `MaskMandate` while other modifiers like
`Antiviral` still multiply:

```rust
fn combine_infectiousness_modifiers(
    &self,
    _person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    if active.contains(Quarantine) {
        return active.product_without(MaskMandate);
    }
    active.product()
}
```

### Mixed rules and per-person logic

For example, masks and ventilation combine additively and then multiply with an
antiviral, or depend on a property on `person`:

```rust
fn combine_infectiousness_modifiers(
    &self,
    person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    let mask = active.get(MaskMandate).unwrap_or(1.0);
    let vent = active.get(Ventilation).unwrap_or(1.0);
    let antiviral = active.get(Antiviral).unwrap_or(1.0);
    let env = (1.0 - (1.0 - mask) - (1.0 - vent)).max(0.0);
    if self.get_property::<_, Isolated>(person).0 {
        return env.min(antiviral);
    }
    env * antiviral
}
```

`ActiveModifiers` methods:

| Method                   | Returns                                                          |
| ------------------------ | ---------------------------------------------------------------- |
| `product()`              | Product of every active factor (`1.0` if empty)                  |
| `min()` / `max()`        | Smallest or largest active factor (`1.0` if empty)               |
| `additive_reduction()`   | `(1.0 - sum(1.0 - factor)).max(0.0)`                             |
| `contains(kind)`         | Whether `kind` is active                                         |
| `get(kind)`              | Factor of `kind`, if active (product if multiple entries share it) |
| `product_without(kind)`  | Product of every active factor except `kind`                     |
| `values()`               | Iterator over all active factors                                 |
| `len()` / `is_empty()`   | Number of active entries                                         |

Per-attempt reads (`setting_*_modifier` and `layer_*_modifier`) only receive
per-attempt modifiers in `active`, while `infectiousness_multiplier` and
`susceptibility_multiplier` receive a person's own modifiers and general group
modifiers. Within each `(kind, property list)` table, only the single most
specific active entry is passed into `active` (`in_regions` innermost-first,
then `for_residents_of` innermost-first, then unscoped). On infectiousness, the
combined factor must stay at or below `active.product().max(1.0)` so the
transmission loop's forecast bound remains valid.

## Itinerary modifiers

`set_itinerary_modifier_for` redirects shares of a person's
[`Itinerary`](settings.md#itineraries) from one setting kind to another for
everyone matching a `with!` query, optionally scoped to regions and a
simulation-time window:

```rust
define_modifier!(SchoolClosure);
define_modifier!(WorkMobility);

// Close schools located in `marion` from day 10 to day 40, shifting school
// time to home regardless of where pupils live.
context.set_itinerary_modifier_for(
    with!(Person),
    SchoolClosure,
    ItineraryModifier::new()
        .redirect(Setting::School, Setting::Home, 1.0)
        .where_setting_in(Setting::School, [marion])
        .during(10.0..40.0),
);

// Residents of `marion` who work from home shift half of workplace time to home.
context.set_itinerary_modifier_for(
    with!(Person, WorksFromHome(true)),
    WorkMobility,
    ItineraryModifier::new()
        .redirect(Setting::Workplace, Setting::Home, 0.5)
        .for_residents_of([marion]),
);
```

Active itinerary modifiers are applied automatically whenever `itinerary`,
`sample_setting`, `sample_setting_by_rate` or `current_setting_multiplier` is
read. Settings a person does not belong to are masked out before redirecting so
global itineraries do not shift phantom weights into active settings. Because
`max_setting_multiplier` bounds across all of a person's settings regardless of
itinerary, changing or activating itinerary modifiers needs no reforecast.

To also remove compliant people from active group membership (so they do not
receive incoming contacts there or count toward group size `n`), pair itinerary
modifiers with `deactivate_setting_member_for(person, setting, kind)` and
`activate_setting_member_for(person, setting, kind)`, using
`setting_groups_in_region` and `setting_group_members` (or
`setting_group_members_iter` to avoid per-group allocations) to find the
affected members. Keying deactivation by `ModifierKind` keeps overlapping
interventions independent.

- **Precedence**: within the same `(kind, property list)` table, the most
  specific active scope wins (`where_setting_in` innermost-first per setting,
  then `for_residents_of` innermost-first, then unscoped).
- **Layering**: active modifiers of different kinds layer by summing their
  redirect matrices; if total redirects out of one setting exceed `1.0`, that
  row is normalized so 100% of its weight is redistributed and total itinerary
  weight stays `1.0`.
- **Clearing**: set an empty `ItineraryModifier::new()` for a single entry, or
  call `clear_itinerary_modifier::<Setting, _>(kind)` to clear every entry of a
  kind.
