# Settings

Settings organize people into contact contexts using three concepts: _kinds_ of
places (such as household or school), _groups_ that are specific instances of a
kind (such as a particular household or school), and a per-person _itinerary_
that divides their time across kinds.

The snippets use the `Person` entity and `Flu` marker from the
[minimal example](../core-epi.md#a-minimal-example).

`define_settings!` defines the setting-kind type for an entity and its declared
kinds:

```rust
use ixa::core_epi::prelude::*;

define_settings!(pub Setting for Person {
    Household,
    School,
    Community,
});

context.set_setting_alpha(Setting::Household, 1.0);
context.set_setting_alpha(Setting::School, 0.5);
context.set_setting_alpha(Setting::Community, 0.0);
```

Each declared kind is a constant of the type, such as `Setting::Household`, that
can be used anywhere in the model, including in a `match`. Its name is the
identifier unless one is given (`Household = "household"`).

`alpha` is the density exponent. Settings follow full participation symmetry
(generalized proportional mixing): each active member `i` contributes their
normalized effective time share `pi_{i, g}` to a group's effective present size
`P_g = sum_{m in g} pi_{m, g}`. The pairwise attempt rate from `i` to `j` in
group `g` is `base_rate * pi_{i, g} * pi_{j, g} * P_g^(alpha - 1)`, which is
symmetric in `i` and `j`.

Member `i`'s multiplier in group `g` (`setting_member_multiplier(i, g)`) is
`(P_g - pi_{i, g}) * P_g^(alpha - 1)`, and contacts in `g` are sampled in
proportion to each other member's share `pi_{j, g}`:

- With `alpha = 1`, contact rates scale linearly with the effective present
  size of others (`P_g - pi_{i, g}`).
- With `alpha = 0`, contact rates are frequency-dependent (normalized by
  `P_g`).
- For a single participant or a closed group, the multiplier is `0.0`.
- When everyone in a group spends 100% of their time there, `P_g = n` and the
  member multiplier is `(n - 1) * n^(alpha - 1)`.

A declared kind needs its `alpha` set before its first group is created.

Kinds can also be added at runtime, for example from a parameters file. They
come after the declared ones, and `define_settings!(pub Setting for Person)`
with no list leaves all of them to runtime:

```rust
let church = context.add_setting_kind::<Setting>("church", 0.5);
assert_eq!(context.setting_kind_by_name::<Setting>("church"), Some(church));
```

## Group data and hierarchies

Each group instance is identified by a lightweight typed handle
`SettingGroupId<Setting>`. Pass `, data = T` to `define_settings!` (mirroring
`define_network!`) to store arbitrary per-group data directly on each group,
with no `Copy` bound and no `Property` machinery. When `, data = ...` is
omitted, the data type defaults to `()`.

This lets a school sit inside a
[hierarchy](../hierarchies.md#named-levels-and-overlapping-regions) (for
example, a `SchoolDistrict` under both a `County` and a `HealthZone`), or
across separate hierarchies, with no special region subsystem:

```rust
define_hierarchy!(pub Zone);

#[derive(Default)]
struct PlaceData {
    zone: Option<ZoneId>,
}

define_settings!(pub Setting for Person {
    Household,
    School,
    Community,
}, data = PlaceData);

// Create a group with its data directly:
let lincoln_high = context.create_setting_group(
    Setting::School,
    PlaceData { zone: Some(lincoln_high_zone) },
);

// Or map external keys from a line list with `IdRegistry` (dropped after setup):
let mut households: IdRegistry<String, SettingGroupId<Setting>> = IdRegistry::new();
let home = households.get_or_create_ref(&mut context, "HH001", |ctx| {
    ctx.create_setting_group(
        Setting::Household,
        PlaceData { zone: Some(marion_county) },
    )
});
context.add_setting_member(home, person);

// Read group data, size, member share, or member multiplier:
let zone = context.setting_group_data(lincoln_high).zone;
let size = context.setting_group_size(home);
let share = context.setting_member_share(person, home);
let multiplier = context.setting_member_multiplier(person, home);

// A group everyone is in, with no member list to store:
context.create_population_setting_group(Setting::Community, PlaceData::default());

// Inspect all groups of a kind in a given hierarchy node (county, health district, school district):
let schools_in_central: Vec<SettingGroupId<Setting>> = context
    .setting_groups(Setting::School)
    .into_iter()
    .filter(|&group| {
        context
            .setting_group_data(group)
            .zone
            .is_some_and(|z| context.hierarchy_contains(central_health, z))
    })
    .collect();
```

When `define_settings!` omits `, data = ...`, the data type defaults to `()`,
so `create_setting_group(Setting::Household, ())` takes `()`.

## Multiple groups per kind and group closures

A person can belong to more than one group of the same setting kind (for
example, a supply teacher working at two schools, or a worker with two jobs).
Use `add_setting_member` (weight `1.0`) or `add_setting_member_weighted` to
assign relative weights within that kind:

```rust
// Role itinerary gives 0.5 Home, 0.5 School.
// Splitting School 3:2 across Oakridge Middle and Maple Elementary gives
// effective shares 0.5 Home, 0.3 Oakridge Middle, 0.2 Maple Elementary.
context.add_setting_member(home, supply_teacher);
context.add_setting_member_weighted(oakridge_middle, supply_teacher, 3.0);
context.add_setting_member_weighted(maple_elementary, supply_teacher, 2.0);

assert_eq!(
    context.setting_groups_of(supply_teacher, Setting::School),
    vec![oakridge_middle, maple_elementary]
);
```

Use `remove_setting_member(group, person)` to remove a person from one group,
or `set_setting_member_active(group, person, false / true)` to temporarily
deactivate or reactivate a single person in one group. Check membership status
with `is_setting_member_active(group, person)`, or query assigned groups
(including inactive memberships and closed groups) with
`assigned_setting_group(person, setting)` and
`assigned_setting_groups(person, setting)`.

To close or reopen an entire group in O(1) without touching its member list,
call `set_setting_group_active(group, false / true)`:

```rust
// Close specific schools:
for school in [lincoln_high, oakridge_middle] {
    context.set_setting_group_active(school, false);
}

// Close every school in the Central Health District:
for school in context.setting_groups(Setting::School) {
    if context
        .setting_group_data(school)
        .zone
        .is_some_and(|z| context.hierarchy_contains(central_health, z))
    {
        context.set_setting_group_active(school, false);
    }
}
```

A closed group reports size `0` and multiplier `0.0` and is skipped during
sampling, while preserving its member list and `max_size`. Reopening it
restores all active members with no reforecasting needed. If a supply teacher's
`oakridge_middle` closes while `maple_elementary` stays open, their `School`
share shifts to `maple_elementary`; if all of their schools close, their
`School` share redistributes across their remaining open kinds.

## Itineraries

```rust
context.set_itinerary_assignment(Itinerary::new([
    (Setting::Household, 0.6),
    (Setting::Community, 0.4),
]));
```

An itinerary determines where a person's attempts occur, not how many they make:
shares are normalized across the open settings the person belongs to. If
someone has no active open group of a given kind, that share is redistributed
across their remaining settings.

To shift a setting kind's share into other kinds while preserving the unit sum
(for example, weekend schedules or school breaks), use `Itinerary::redirect`:

```rust
let weekday = Itinerary::new([
    (Setting::Household, 0.3),
    (Setting::School, 0.5),
    (Setting::Community, 0.2),
]);
// Shift 100% of School share equally into Household and Community (0.55 / 0.0 / 0.45).
let weekend = weekday.redirect(Setting::School, [
    (Setting::Household, 0.5),
    (Setting::Community, 0.5),
]);
```

To restrict an itinerary to a subset of setting kinds (for example, the kinds a
person is assigned to before applying a redirect), use `Itinerary::restrict`.

`set_itinerary_assignment` accepts a single itinerary for everyone, an
`ItineraryAssignment::by_property` mapping from a property value (which
synchronously keeps group effective sizes in sync whenever that property
changes), or an `ItineraryAssignment::individual` closure taking
`(&Context, EntityId)` (useful for calibrating itineraries by role and region
together; if the closure reads external state that changes mid-simulation, call
`set_itinerary_assignment` again after changing it).
`override_itinerary` replaces the itinerary for one person, and
`clear_itinerary_override` undoes it:

```rust
// Isolate at home, then return to the usual itinerary.
context.override_itinerary(person, Itinerary::new([(Setting::Household, 1.0)]));
context.clear_itinerary_override::<Setting>(person);
```

An override also marks the person inactive in any list group whose kind has zero
share in the override (except population groups, where members cannot be
deactivated), so they cannot be drawn as a contact there and do not count toward
its size. Clearing the override reactivates them. Explicit deactivations are
tracked separately: calling `set_setting_member_active(group, person, false)`
during an override keeps the person inactive after the override is cleared, and
calling `set_setting_member_active(group, person, true)` for an excluded kind
takes effect once the override is cleared.

Unlike overrides, `set_itinerary_assignment` does not change active membership
lists. Omitting a kind in an itinerary assignment still gives that person share
`0.0` in those groups (so they contribute `0.0` to `P_g` and are never sampled
as a contact there), while `setting_group_size` and `setting_group_members`
continue to list them unless you also call `set_setting_group_active` or
`set_setting_member_active`.

Because overrides change group sizes, models that use them should use the
"Changing itineraries or groups" approach below.

## Using settings in the loop

Set `type Place = (Setting, SettingGroupId<Setting>);` on `InfectionManager` so
every attempt carries both the setting kind and the specific
`SettingGroupId<Setting>` where it happened. Policies can then inspect the
setting kind, the group ID, or any data stored on the group via
`setting_group_data`.

Either approach below produces attempts in each setting at the rate
`base_rate * share * setting_member_multiplier(person, group)` (before
modifiers and policies, which the loop applies automatically), with contacts
drawn in proportion to each other member's participation share.

**Fixed itineraries and groups.** The contact multiplier is
`current_setting_multiplier`: the average of the person's group multipliers,
weighted by their itinerary. The forecast uses that multiplier directly, so no
proposals are rejected, and `sample_contact` delegates to
`sample_setting_attempt::<Setting>`:

```rust
impl TransmissionManager<Flu> for Context {
    fn contact_multiplier(&self, person: PersonId) -> f64 {
        self.current_setting_multiplier::<Setting>(person)
    }

    fn sample_contact(
        &self,
        person: PersonId,
    ) -> Option<ContactAttempt<Person, (), (Setting, SettingGroupId<Setting>)>> {
        self.sample_setting_attempt::<Setting>(person)
    }
}
```

**Changing itineraries or groups.** When members are deactivated and reactivated
or itineraries are overridden, forecast at `max_setting_multiplier` and delegate
`evaluate_forecast` to `evaluate_setting_forecast::<Setting>`:

```rust
impl TransmissionManager<Flu> for Context {
    fn max_contact_multiplier(&self, person: PersonId) -> f64 {
        self.max_setting_multiplier::<Setting>(person)
    }

    fn evaluate_forecast(
        &self,
        person: PersonId,
        forecast: f64,
    ) -> Option<ContactAttempt<Person, (), (Setting, SettingGroupId<Setting>)>> {
        self.evaluate_setting_forecast::<Setting>(person, forecast)
    }
}
```

`evaluate_setting_forecast` draws a setting by itinerary ratio, thins by the
group's multiplier, draws a contact in that group, and attaches
`(setting, group).into()` as the `Place`.

`examples/core-epi-settings` loads a line list, uses `evaluate_setting_forecast`,
and counts infections by setting via `on_infected`'s `place`.
For a model mixing settings with a contact network, see
[Settings + network hybrid](transmission.md#example-settings--network-hybrid).
