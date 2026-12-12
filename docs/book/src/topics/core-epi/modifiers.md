# Modifiers and Policies

Modifiers change how infections spread or where people spend their time without
rewriting your transmission loop or mutating setting memberships. There are two
modifier families that share the same kinds, groups, time windows, predicates,
and handle lifecycle:

- **Transmission modifiers (`TransmissionModifier`)**: scale a person's
  infectiousness or susceptibility. Applied automatically by the transmission
  loop (the infector's to each attempt, and the contact's to the attempt's
  probability of infecting).
- **Itinerary modifiers (`ItineraryModifier`)**: transform a person's
  [setting itinerary](settings.md#itineraries) (redirecting, restricting,
  scaling, or replacing where their contacts occur).

Each family has two scopes:

- **Per-person modifiers (`set_modifier` / `set_itinerary_modifier`)**: attached
  to one person (vaccines, antivirals, home isolation, quarantine,
  hospitalization).
- **Policies (`set_policy` / `set_itinerary_policy`)**: rules evaluated across
  the population or matching subgroups and places (mask mandates, school
  policies, weekends, regional work-from-home orders).

| Concept | Transmission (`InfectionManager`) | Itinerary (`SettingsExt`) |
| --- | --- | --- |
| Builder | `TransmissionModifier::new()` | `ItineraryModifier::new()` |
| Per-person install | `set_modifier(person, kind, effect)` | `set_itinerary_modifier(person, kind, effect)` |
| Per-person remove | `remove_modifier(person, kind)` | `remove_itinerary_modifier::\<S>(person, kind)` |
| Clear handle | `clear_modifier(handle)` | `clear_itinerary_modifier::\<S>(handle)` |
| Clear kind for all | `clear_all_modifiers(kind)` | `clear_all_itinerary_modifiers::\<S>(kind)` |
| Policy install | `set_policy(kind, effect)` | `set_itinerary_policy(kind, effect)` |
| Policy clear | `clear_policy(handle_or_kind)` | `clear_itinerary_policy::\<S>(handle_or_kind)` |
| Handle types | `ModifierHandle`, `PolicyHandle` | `ItineraryModifierHandle`, `ItineraryPolicyHandle` |

## Shared building blocks

### Kinds (`define_modifier!` and `add_modifier_kind`)

Every modifier or policy is keyed by a _kind_. Setting the same kind again
replaces the previous entry for that scope, while entries of different kinds
(and a per-person modifier alongside a policy of the same kind) compose.

`define_modifier!` declares a kind as a zero-sized type that works for both
transmission and itinerary modifiers:

```rust
use ixa::core_epi::prelude::*;

define_modifier!(pub Mask);
define_modifier!(pub Vaccine);
define_modifier!(pub HomeIsolation);
define_modifier!(pub Weekend);
```

Kinds can also be added at runtime, for example from a parameters file, with
`add_modifier_kind`:

```rust
for (name, factor) in interventions {
    let kind = context.add_modifier_kind(&name);
    context.set_policy(kind, TransmissionModifier::new().infectiousness(factor));
}

// Later, look up and clear by name.
let ventilation = context.modifier_kind_by_name("ventilation").unwrap();
context.clear_policy(ventilation);
```

`modifier_kinds()`, `modifier_kind_by_name(name)`, and `modifier_name(id)`
inspect runtime kinds.

### Handles, replacement, and clearing

Each `set_*` call returns a handle tied to that exact installation (and scoped
to its pathogen model or setting type):

- Pass the **handle** to `clear_modifier` / `clear_policy` (or
  `clear_itinerary_modifier` / `clear_itinerary_policy`) to remove only that
  installation. If the kind was already replaced by a newer installation, the
  stale handle is a no-op.
- Pass a **kind** to `remove_modifier(person, kind)` /
  `remove_itinerary_modifier::\<S>(person, kind)` to remove that kind from one
  person.
- Pass a **kind** to `clear_all_modifiers(kind)` /
  `clear_all_itinerary_modifiers::\<S>(kind)` to clear that per-person kind
  across every person, or to `clear_policy(kind)` /
  `clear_itinerary_policy::\<S>(kind)` to clear a policy unconditionally.
- Passing an empty ungrouped modifier (`TransmissionModifier::new()` or
  `ItineraryModifier::new()`) to `set_*` also removes that entry.

### Time windows (`clock_time`)

`.clock_time(range)` limits any modifier or policy to a simulation-time range
(`10.0..60.0`, `10.0..`, `..=60.0`) or a [calendar](../calendar-dates.md)
`Date`, `Week`, or `Day` range (`mar_15..jun_01`, `mar_15..=jun_01`,
`w12..=w20`). Inclusive calendar bounds (`start..=end`) cover the entire end
day or week, matching `Date::end_of` and `#[calendar(inclusive)]`, and resolve
against `context.set_start_date(...)` (and `context.set_week_system(...)` for
weeks) when installed. Windows are evaluated lazily: they schedule no plans and
do not keep the simulation running after everyone recovers.

For windows relative to a person's infection time, check
`ctx.infection_time(person)` inside `infectiousness_fn` or `.when(...)`.

### Predicates (`when` and `when_property`)

Both modifier builders support person-level predicates, and chaining multiple
calls combines them with logical AND (`&&`):

- `.when_property(|value: MyProp| ...)`: matches a single entity property
  (including derived properties). On `ItineraryModifier`, `.when_property` also
  subscribes to property changes so cached setting group sizes update
  synchronously when a mutable property changes.
- `.when(|ctx, person| ...)`: arbitrary predicate over `(context, person)` for
  hierarchies, setting memberships, or multi-property checks.
- `.when_place(|ctx, person, place| ...)` (`TransmissionModifier` only):
  restricts a transmission modifier to contact attempts carrying a matching
  [`Place`](transmission.md#contact-structure-and-place).

### Groups and priority (`define_modifier_group!`)

By default, entries of different kinds compose (transmission factors multiply;
itinerary transforms chain). When multiple rules belong to the same intervention
family, such as overlapping county and health-district mandates, declare a group
with `define_modifier_group!` to control how collisions inside that family
resolve while unrelated groups still compose independently:

```rust
// Omitting the Combine rule defaults to Combine::HighestPriority.
define_modifier_group!(pub Masking);
define_modifier_group!(pub WorkFromHome);
define_modifier_group!(pub Ventilation, Combine::Min);
```

| `Combine` rule | Transmission modifiers | Itinerary modifiers |
| --- | --- | --- |
| `Combine::HighestPriority` (default) | Keeps only entries with the highest `.priority(...)` (ties multiply; a higher-priority `1.0` acts as an exemption) | Keeps only entries with the highest `.priority(...)` (an empty `.group(G)` entry at higher priority acts as an exemption) |
| `Combine::Multiply` | Multiplies all active factors in the group | Not supported |
| `Combine::Min` | Keeps the smallest (strictest) active factor | Not supported |
| `Combine::Max` | Keeps the largest active factor | Not supported |
| `Combine::Custom(f)` | Calls `f(&[f64]) -> f64` (on infectiousness, must stay at or below the product of active factors clamped to at least `1.0`) | Not supported |

---

## Transmission modifiers (`TransmissionModifier`)

### Per-person transmission modifiers (`set_modifier`)

`set_modifier` attaches a `TransmissionModifier` to one person. By default it
takes effect immediately and persists across reinfections until replaced or
removed. A single modifier can scale infectiousness, susceptibility, or both:

```rust
define_modifier!(Mask);
define_modifier!(Vaccine);

let handle = context.set_modifier(
    person,
    Mask,
    TransmissionModifier::new()
        .infectiousness(0.5)
        .susceptibility(0.5),
);

context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility(0.5),
);

// Clear by handle (ignores newer replacements), remove from one person,
// or clear the kind across everyone.
context.clear_modifier(handle);
context.remove_modifier(person, Vaccine);
context.clear_all_modifiers(Mask);
```

### Time-varying transmission factors

Use constants, piecewise-constant `StepFn`s, or closures:

```rust
// 1. Constant factor in a simulation-time window.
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

// 2. StepFn indexed by elapsed time since the modifier took effect
// (call time, or the start of clock_time if later): 80% protection for 90 days, then 50%.
let protection = StepFn::new(0.2).step_at(90.0, 0.5);
context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility(protection),
);

// 3. Dynamic closure (susceptibility_fn also receives attempt details, such as a variant).
context.set_modifier(
    person,
    Vaccine,
    TransmissionModifier::new().susceptibility_fn(
        |_ctx, _person, elapsed, _details| (0.5 + 0.5 * elapsed / 180.0).min(1.0),
    ),
);
```

Infectiousness factors above `1.0` are supported for constants and `StepFn`s,
which track their upper bound automatically; `infectiousness_fn` closures must
return finite values in `[0, 1]`. Raising a per-person infectiousness bound only
reforecasts that person; raising a policy bound reforecasts all currently
infectious people automatically.

When constructing a `TransmissionModifier` outside a `set_modifier` or
`set_policy` call, use `TransmissionModifier::for_model::\<MyModel>()` so chained
`.when(...)` and `.when_place(...)` closures infer their parameter types without
annotations.

### Transmission policies (`set_policy`)

`set_policy` installs a rule evaluated lazily at each contact attempt with no
pass over the population. Gate policies with `.when_property`, `.when`, and
`.when_place`:

```rust
define_modifier!(RegionMaskPolicy);
define_modifier!(TeacherPolicy);
define_modifier!(SchoolSetPolicy);
define_modifier!(DistrictPolicy);

// 1. Residents of `state` who wear a mask, outside households, from day 10 to day 70.
context.set_policy(
    RegionMaskPolicy,
    TransmissionModifier::new()
        .infectiousness(StepFn::new(0.4).step_at(30.0, 0.7))
        .susceptibility(StepFn::new(0.6).step_at(30.0, 0.8))
        .clock_time(10.0..70.0)
        .when_property(|mask: WearsMask| mask.0)
        .when(move |ctx, person| {
            ctx.get_property::<Person, HomeCounty>(person)
                .0
                .is_some_and(|county| ctx.hierarchy_contains(state, county))
        })
        .when_place(|_ctx, _person, place| !matches!(place, HybridPlace::Household(_))),
);

// 2. Everyone with a specific role.
context.set_policy(
    TeacherPolicy,
    TransmissionModifier::new()
        .susceptibility(0.5)
        .when_property(|role: Role| role == Role::Teacher),
);

// 3. Contacts inside a specific set of schools.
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

// 4. All schools under a district in a hierarchy.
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
```

### Overlapping regions, exemptions, and scaling

Use `define_modifier_group!` when a handful of overlapping jurisdictions set
competing rules in the same family:

```rust
define_modifier_group!(pub Masking); // Combine::HighestPriority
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

// Priority 3: Exemption (factor 1.0) cancels lower-priority Masking policies in Marion County.
context.set_policy(
    MarionExemption,
    TransmissionModifier::new()
        .group(Masking)
        .priority(3)
        .infectiousness(1.0)
        .when_place(move |ctx, _, place| in_zone(ctx, place, marion_county)),
);
```

> [!TIP]
> Each installed policy is evaluated on every contact attempt (`O(policies)`).
> That is fast for a handful of statewide or regional policies. If your model
> has dozens to thousands of county- or district-specific policies, store the
> per-zone factor (such as `Option\<StepFn>`) on each node in a
> [hierarchy](../hierarchies.md) and install a **single** policy whose closure
> walks `ctx.ancestors(zone)` in `O(depth)`:
>
> ```rust
> context.set_policy(
>     ZoneMaskPolicy,
>     TransmissionModifier::for_model::<Flu>()
>         .infectiousness_fn(|ctx, person, _| {
>             let now = ctx.get_current_time();
>             let Some(zone) = ctx.get_property::<Person, HomeZone>(person).0 else {
>                 return 1.0;
>             };
>             ctx.ancestors(zone)
>                 .find_map(|z| ctx.node_data(z).mask_factor.as_ref().map(|s| s.at(now)))
>                 .unwrap_or(1.0)
>         }),
> );
> ```

### Custom whole-model combination (`ActiveModifiers`)

To change how separate groups and ungrouped transmission modifiers combine
across the whole model, override `combine_infectiousness_modifiers` or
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

`ActiveModifiers` methods: `product()`, `min()`, `max()`, `contains(kind)`,
`get(kind)`, `contains_group(group)`, `get_group(group)`, `values()`, `len()`,
and `is_empty()`. Entries belonging to a `ModifierGroup` are resolved before
reaching `ActiveModifiers` and are inspected with `contains_group` / `get_group`.

On infectiousness, the combined factor must stay at or below the product of
active factors clamped to at least `1.0` so the forecast bound remains valid.

### Inspecting transmission modifiers (`TransmissibilityExt`)

The transmission loop applies modifiers automatically, so models do not read
them inside `evaluate_forecast`. For reports and tests, `TransmissibilityExt`
provides readers matching what the loop evaluates:

| Method | Returns |
| --- | --- |
| `infectiousness_multiplier(person)` | Active modifiers/policies not requiring a `Place` |
| `infectiousness_multiplier_at(person, &place)` | All active modifiers/policies for `place` |
| `infectiousness_multiplier_bound(person)` | Forecast bound for `person` (person bound times policy bound) |
| `susceptibility_multiplier(person, &details)` | Active susceptibility modifiers/policies without a `Place` |
| `susceptibility_multiplier_at(person, &details, &place)` | All active susceptibility modifiers/policies for `place` |
| `susceptibility(person, infector, &details)` | `base_susceptibility` times `susceptibility_multiplier` |
| `susceptibility_at(person, infector, &details, &place)` | `base_susceptibility` times `susceptibility_multiplier_at` |

---

## Itinerary modifiers (`ItineraryModifier`)

Itinerary modifiers layer temporary schedule changes on top of a person's base
itinerary (set with [`set_itinerary_assignment`](settings.md#itineraries))
without mutating their active setting memberships.

### Available itinerary transforms

Transforms on an `ItineraryModifier` chain in call order:

| Method | Effect on the current itinerary |
| --- | --- |
| `.redirect(from, targets)` | Moves `ratio(from) * fraction` from `from` to each `(target, fraction)` |
| `.exclude(settings)` | Drops the given setting kinds and renormalizes the rest (`None` if none remain) |
| `.restrict(settings)` | Keeps only the given setting kinds and renormalizes (`None` if none remain) |
| `.scale(setting, factor)` | Multiplies `setting`'s share by `factor` and renormalizes |
| `.replace(itinerary)` | Replaces the current itinerary outright |
| `.clear()` | Complete isolation: empties the itinerary (`None`, zero contacts everywhere) |
| `.transform(f)` | Custom `Fn(&Context, EntityId, Option\<Itinerary>) -> Option\<Itinerary>` |

### Stacking order, priorities, and groups

Because itinerary transforms do not commute, active matching modifiers are
applied in a deterministic pipeline:

1. Within any `.group(G)` (`Combine::HighestPriority`), only the highest-priority
   active entry runs. An empty `ItineraryModifier::\<Setting>::new().group(G).priority(high)`
   acts as an exemption canceling lower-priority entries in `G`.
2. Surviving modifiers run sequentially in **ascending `.priority(...)`** order
   (on equal priority: policies run before per-person modifiers, then in
   installation order). Higher-priority modifiers run last and override
   lower-priority ones.

### Example: overlapping calendar, WFH, isolation, and hospitalization

```rust
define_modifier!(Weekend);
define_modifier!(StateWfh);
define_modifier!(CountyWfh);
define_modifier!(WfhExemption);
define_modifier!(HomeIsolation);
define_modifier!(Quarantine);
define_modifier!(Hospitalized);
define_modifier_group!(WorkFromHome); // Combine::HighestPriority

// 1. Policies (low priority): weekend redirect + overlapping WFH mandates.
context.set_itinerary_policy(
    Weekend,
    ItineraryModifier::new()
        .redirect(Setting::School, [(Setting::Household, 0.5), (Setting::Community, 0.5)])
        .redirect(Setting::Workplace, [(Setting::Household, 0.8), (Setting::Community, 0.2)]),
);

context.set_itinerary_policy(
    StateWfh,
    ItineraryModifier::new()
        .redirect(Setting::Workplace, [(Setting::Household, 0.5)])
        .group(WorkFromHome)
        .priority(1),
);
context.set_itinerary_policy(
    CountyWfh,
    ItineraryModifier::new()
        .redirect(Setting::Workplace, [(Setting::Household, 0.8)])
        .group(WorkFromHome)
        .priority(2)
        .when(move |ctx, person| in_county(ctx, person, marion_county)),
);
// Essential worker exempted from WFH mandates:
context.set_itinerary_modifier(
    essential_worker,
    WfhExemption,
    ItineraryModifier::<Setting>::new()
        .group(WorkFromHome)
        .priority(3),
);

// 2. Per-person interventions stack independently without clobbering each other.
let iso = context.set_itinerary_modifier(
    person,
    HomeIsolation,
    ItineraryModifier::new()
        .restrict([Setting::Household])
        .clock_time(now..now + 5.0)
        .priority(10),
);
let quar = context.set_itinerary_modifier(
    person,
    Quarantine,
    ItineraryModifier::new()
        .restrict([Setting::Household])
        .clock_time(now..now + 10.0)
        .priority(10),
);

// 3. Hospitalization (priority 20) overrides isolation and quarantine while active.
let hosp = context.set_itinerary_modifier(
    person,
    Hospitalized,
    ItineraryModifier::new()
        .replace(Itinerary::new([(Setting::Hospital, 1.0)]))
        .priority(20),
);

// Discharging restores HomeIsolation / Quarantine underneath if still active.
context.clear_itinerary_modifier::<Setting>(hosp);
context.clear_itinerary_modifier::<Setting>(iso);
context.clear_itinerary_modifier::<Setting>(quar);
```

### Mutable properties on itinerary modifiers (`when_property`)

Settings cache each group's effective present size `P_g = sum pi_{m, g}` so
contact sampling stays fast:

- Use `.when(|ctx, person| ...)` for static attributes (home county, age cohort,
  hierarchy membership).
- Use `.when_property(|value: MyProp| ...)` whenever the predicate depends on a
  **mutable** property (including derived properties). It updates only that
  person's groups in `O(1)` when the property changes, and unsubscribes
  automatically when the modifier or policy is replaced or cleared:

```rust
define_modifier!(SymptomStayHome);

context.set_itinerary_policy(
    SymptomStayHome,
    ItineraryModifier::new()
        .restrict([Setting::Household])
        .when_property(|symptomatic: Symptomatic| symptomatic.0)
        .priority(10),
);
```

### Effect on memberships and the transmission loop

- **Memberships stay intact**: itinerary modifiers never remove people from
  `setting_group_size` or `setting_group_members`. When a modifier zeroes a
  person's share in a setting, their `setting_member_share` becomes `0.0`, they
  contribute `0.0` to `setting_group_effective_size`, they drop out of
  `setting_group_participants`, and they are never sampled as a contact there.
- **Inspecting the result**: `context.itinerary::\<Setting>(person)` returns the
  final composed `Option\<Itinerary\<Setting>>` at the current simulation time.
- **Transmission loop**: models that use itinerary modifiers should use
  `max_setting_multiplier` and `evaluate_setting_forecast` (see
  [Changing itineraries or groups](settings.md#using-settings-in-the-loop)).
  Because `max_setting_multiplier` bounds every setting regardless of itinerary,
  adding, changing, or clearing itinerary modifiers requires no manual
  reforecasting.
