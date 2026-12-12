# Modifiers and Policies

Modifiers and policies scale a person's infectiousness or susceptibility. Both
use the same `TransmissionModifier` builder and are applied automatically by the
transmission loop (the infector's to each attempt, and the contact's to the
attempt's probability of infecting).

- **`set_modifier(person, kind, effect)`**: attaches a modifier to one person
  (vaccines, antivirals, individual symptoms). Stored per person, so raising one
  person's infectiousness above `1.0` only reforecasts that person.
- **`set_policy(kind, effect)`**: installs a population or place-based rule
  (mask mandates, school policies, role-based interventions). Evaluated lazily
  at each attempt with no pass over the population.

Each modifier or policy has a _kind_: setting the same kind again replaces the
previous entry, while entries of different kinds (and a per-person modifier plus
a policy of the same kind) combine (by multiplication by default).

## Modifier kinds

`define_modifier!` declares a kind as a zero-sized type. Each module can declare
its own:

```rust
use ixa::core_epi::prelude::*;

define_modifier!(pub Mask);
define_modifier!(pub Vaccine);
```

Kinds can also be added at runtime, for example from a parameters file, with
`add_modifier_kind`:

```rust
for (name, factor) in interventions {
    let kind = context.add_modifier_kind(&name);
    context.set_policy(kind, TransmissionModifier::new().infectiousness(factor));
}

// Later, by name.
let ventilation = context.modifier_kind_by_name("ventilation").unwrap();
context.clear_policy(ventilation);
```

`modifier_kinds()`, `modifier_kind_by_name(name)`, and `modifier_name(id)`
inspect runtime kinds.

## Per-person modifiers (`set_modifier`)

`set_modifier` applies a `TransmissionModifier` to one person. By default it
takes effect immediately and persists across reinfections until replaced or
removed. A single `TransmissionModifier` can set infectiousness, susceptibility,
or both:

```rust
define_modifier!(Mask);
define_modifier!(Vaccine);

// Halves this person's infectiousness and susceptibility until removed.
let handle = context.set_modifier(
    person,
    Mask,
    TransmissionModifier::new()
        .infectiousness(0.5)
        .susceptibility(0.5),
);

// Halves susceptibility only.
context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility(0.5),
);

// Remove one installation via handle (leaves newer replacements untouched),
// remove one kind from one person, or clear a kind across everyone.
context.clear_modifier(handle);
context.remove_modifier(person, Vaccine);
context.clear_modifier(Mask);
```

Passing an empty `TransmissionModifier::new()` to `set_modifier` also removes
that kind from `person`.

## Time windows and time-varying factors

`clock_time` limits a modifier or policy to a simulation-time range
(`10.0..60.0`, `10.0..`, `..=60.0`). Windows are checked on read, so they
schedule no plans and do not keep the simulation running. For windows relative
to a person's infection time, check `ctx.infection_time(person)` inside
`infectiousness_fn` or `.when(...)`:

```rust
// Clock-time window on one person:
let start = context.get_current_time() + 1.0;
let end = context.infectiousness_end_time(person).unwrap();
if start < end {
    context.set_modifier(
        person,
        Antiviral,
        TransmissionModifier::new()
            .infectiousness(0.25)
            .clock_time(start..end),
    );
}
```

For piecewise-constant factors indexed by time elapsed since the modifier took
effect (the call time, or the start of `clock_time`), pass a `StepFn`:

```rust
// 80% protection for 90 days, then 50%.
let protection = StepFn::new(0.2).step_at(90.0, 0.5);
context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility(protection),
);
```

For arbitrary functions, use `infectiousness_fn` or `susceptibility_fn`:

```rust
// Protection that wanes linearly over 180 days.
context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility_fn(
        |_context, _person, elapsed, _details| (0.5 + 0.5 * elapsed / 180.0).min(1.0),
    ),
);
```

Infectiousness factors above `1.0` are supported for constants and `StepFn`s,
which track their maximum automatically (closures via `infectiousness_fn` are
bounded to `[0, 1]`).
For a per-person modifier, raising the bound only reforecasts that person; for a
policy, raising the bound reforecasts all currently infectious people.

When building a modifier before passing it to `set_modifier` or `set_policy`,
use `TransmissionModifier::for_model::<MyModel>()` so chained `.when(...)` and
`.when_place(...)` closures infer their argument types without explicit
annotations.

## Policies (`set_policy`)

`set_policy` installs a rule evaluated across the population. Use `.when(...)`
for conditions on a person (properties, hierarchies, memberships) and
`.when_place(...)` for conditions involving the attempt's
[`Place`](transmission.md#contact-structure-and-place).
Calling `.when` or `.when_place` more than once combines predicates with
logical AND (`&&`).

### Policy for everyone in a hierarchy

Combine [hierarchies](../hierarchies.md#creating-a-simple-hierarchy)
with `.when` and `.when_place`:

```rust
define_modifier!(RegionMaskPolicy);

// Residents of `state` (covering every county inside it) who wear a mask,
// outside households, from day 10 to day 70.
context.set_policy(
    RegionMaskPolicy,
    TransmissionModifier::new()
        .infectiousness(StepFn::new(0.4).step_at(30.0, 0.7))
        .susceptibility(StepFn::new(0.6).step_at(30.0, 0.8))
        .clock_time(10.0..70.0)
        .when(move |ctx, person| {
            ctx.get_property::<Person, WearsMask>(person).0
                && ctx
                    .get_property::<Person, HomeCounty>(person)
                    .0
                    .is_some_and(|county| ctx.hierarchy_contains(state, county))
        })
        .when_place(|_ctx, _person, place| {
            !matches!(place, HybridPlace::Household(_))
        }),
);
```

### Policy for everyone with a role

```rust
define_modifier!(TeacherPolicy);

context.set_policy(
    TeacherPolicy,
    TransmissionModifier::new()
        .susceptibility(0.5)
        .when(|ctx, person| ctx.get_property::<Person, Role>(person) == Role::Teacher),
);
```

### Policy for specific schools, districts, or child settings

Match people by their active setting memberships (`setting_groups_of`), or
match contact attempts by `Place` against a set of schools, a school district,
or every child setting under a county or health zone:

```rust
define_modifier!(SchoolSetPolicy);
define_modifier!(DistrictPolicy);
define_modifier!(CountyChildPolicy);

// 1. Contacts inside a particular set of schools.
let target_schools: HashSet<SettingGroupId<Setting>> =
    [lincoln_high, oakridge_middle].into_iter().collect();
context.set_policy(
    SchoolSetPolicy,
    TransmissionModifier::new()
        .infectiousness(0.5)
        .when_place(move |_ctx, _person, place| {
            matches!(place, HybridPlace::Setting(Setting::School, g) if target_schools.contains(g))
        }),
);

// 2. All schools within Riverview District.
context.set_policy(
    DistrictPolicy,
    TransmissionModifier::new()
        .infectiousness(0.4)
        .when_place(move |ctx, _person, place| {
            matches!(place, HybridPlace::Setting(Setting::School, g)
                if ctx.setting_group_data(*g).zone
                    .is_some_and(|z| ctx.hierarchy_contains(riverview_district, z)))
        }),
);

// 3. All child settings (schools, homes, workplaces) under Marion County.
context.set_policy(
    CountyChildPolicy,
    TransmissionModifier::new()
        .susceptibility(0.6)
        .when_place(move |ctx, _person, place| {
            matches!(place, HybridPlace::Setting(_, g)
                if ctx.setting_group_data(*g).zone
                    .is_some_and(|z| ctx.hierarchy_contains(marion_county, z)))
        }),
);
```

### Clearing policies

`set_policy` returns a `PolicyHandle`. Pass the handle to `clear_policy(handle)`
to remove only that installation (leaving newer replacements intact), or pass
the kind to `clear_policy(Kind)` to remove the policy unconditionally.

## Modifier groups (overlapping regions and priority)

By default, every active modifier and policy multiplies together. When policies
belong to the same intervention family (for example, overlapping mask mandates
from Marion County and the Central Health District), declare a group with
`define_modifier_group!` to choose how collisions inside that family resolve.
Separate groups (such as `Masking` and `Antiviral`) still multiply together.

```rust
define_modifier_group!(pub Masking, Combine::HighestPriority);
define_modifier_group!(pub Ventilation, Combine::Min);

define_modifier!(MarionCountyMask);
define_modifier!(CentralHealthMask);
define_modifier!(MarionExemption);

// Priority 1: Marion County sets a 0.6 mask factor.
context.set_policy(
    MarionCountyMask,
    TransmissionModifier::new()
        .group(Masking)
        .priority(1)
        .infectiousness(0.6)
        .when_place(move |ctx, _, place| in_zone(ctx, place, marion_county)),
);

// Priority 2: Central Health District overrides Marion County where they overlap.
context.set_policy(
    CentralHealthMask,
    TransmissionModifier::new()
        .group(Masking)
        .priority(2)
        .infectiousness(0.4)
        .when_place(move |ctx, _, place| in_zone(ctx, place, central_health)),
);

// Priority 3: An exemption with factor 1.0 cancels lower-priority rules in Marion County.
context.set_policy(
    MarionExemption,
    TransmissionModifier::new()
        .group(Masking)
        .priority(3)
        .infectiousness(1.0)
        .when_place(move |ctx, _, place| in_zone(ctx, place, marion_county)),
);
```

Available `Combine` rules for `define_modifier_group!`:

| Rule | Behavior when multiple entries in the group match |
| ---- | ------------------------------------------------- |
| `Combine::Multiply` | Multiplies all active factors in the group |
| `Combine::Min` | Keeps the smallest (strictest) factor without stacking |
| `Combine::Max` | Keeps the largest factor |
| `Combine::HighestPriority` | Keeps only the entries with the highest `.priority(...)` (ties multiply; a higher-priority `1.0` cancels lower-priority entries) |
| `Combine::Custom(f)` | Calls `f(&[f64]) -> f64` (for example, `\|fs\| if fs.len() > 1 { 1.0 } else { fs[0] }` to cancel on overlap); on infectiousness, must stay at or below the product of active factors clamped to at least `1.0` |

## Custom combination rules

To change how separate groups and ungrouped modifiers combine across the whole
model, override `combine_infectiousness_modifiers` or
`combine_susceptibility_modifiers` on `InfectionManager`:

```rust
// Strictest wins:
fn combine_susceptibility_modifiers(
    &self,
    _person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    active.min()
}

// Quarantine overrides other infectiousness modifiers:
fn combine_infectiousness_modifiers(
    &self,
    _person: PersonId,
    active: &ActiveModifiers,
) -> f64 {
    if let Some(factor) = active.get(Quarantine) {
        return factor;
    }
    active.product()
}
```

`ActiveModifiers` methods: `product()`, `min()`, `max()`,
`contains(kind)`, `get(kind)`, `contains_group(group)`, `get_group(group)`,
`values()`, `len()`, and `is_empty()`. Entries in a `ModifierGroup` are resolved
before reaching `ActiveModifiers` and are inspected with `contains_group` /
`get_group`.

On infectiousness, the combined factor must stay at or below the product of the
active factors clamped to at least `1.0` so the transmission loop's forecast
bound remains valid.

## Inspecting modifiers (`TransmissibilityExt`)

The transmission loop applies modifiers automatically, so models do not read
them inside `evaluate_forecast`. For reports and tests, `TransmissibilityExt`
provides non-overridable readers matching what the loop evaluates:

| Method | Returns |
| ------ | ------- |
| `infectiousness_multiplier(person)` | Active modifiers/policies not requiring a `Place` |
| `infectiousness_multiplier_at(person, &place)` | All active modifiers/policies for `place` |
| `infectiousness_multiplier_bound(person)` | Forecast bound for `person` (person bound times policy bound) |
| `susceptibility_multiplier(person, &details)` | Active susceptibility modifiers/policies without a `Place` |
| `susceptibility_multiplier_at(person, &details, &place)` | All active susceptibility modifiers/policies for `place` |
| `susceptibility(person, infector, &details)` | `base_susceptibility` times `susceptibility_multiplier` |
| `susceptibility_at(person, infector, &details, &place)` | `base_susceptibility` times `susceptibility_multiplier_at` |
