# Regions

Regions are nested areas, such as states, counties and census tracts. A person
lives in a region and a [setting](settings.md) group is located in one, so an
intervention can cover the residents of some counties or the schools located
in them, and a report can count by county or by state. A
[network](../networks.md) edge can be located in a region too. See
`examples/core-epi-geography` for a complete model on settings and
`examples/core-epi-network-geography` for one on a network.

## Levels

`define_regions!` declares the levels regions nest in, outermost first, as an
enum. A level is named after its identifier or the string given:

```rust
use ixa::core_epi::prelude::*;

define_regions!(pub Region {
    State = "state",
    County = "county",
    Tract = "tract",
});
```

A context has one set of levels, with at most four of them.
`Region::County.name()` gives a level's name.

## Creating regions

`region_for_key` returns the region of a level with a given key inside its
parent, creating it the first time. An outermost region has no parent:

```rust
let indiana = context.region_for_key(Region::State, None, "18");
let marion = context.region_for_key(Region::County, Some(indiana), "18097");
let tract = context.region_for_key(Region::Tract, Some(marion), "18097310100");
```

The key can be any value that hashes and displays, such as a FIPS code. Keys
are compared only among regions with the same parent, so the same key under two
parents is two regions. The parent must be of the level above: a county
directly under no state panics.

Because the call is get-or-create, a population loader can make regions as it
meets them, one row at a time, with no separate pass to build the hierarchy.

## Placing people and setting groups

A person is given the region they live in, at any level. They are then also in
every region around it:

```rust
context.set_region(person, tract);

context.region_of(person, Region::Tract);    // Some(tract)
context.region_of(person, Region::County);   // Some(marion)
context.region_of(person, Region::State);    // Some(indiana)
```

A setting group is given the region it is located in the same way. A school
can be in another county than the homes of its pupils:

```rust
let school = context.setting_group_for_key(Setting::School, &row.school_id);
context.set_setting_group_region(school, marion);

context.setting_group_region(school);   // Some(marion)
```

A person or group can stop short of the innermost level, for example a
workplace known only by county.

## Placing network edges

A network model keeps the region of an edge wherever it suits, usually in the
edge data, and passes it when it reads the modifiers for an attempt along that
edge:

```rust
// An edge's data is the county the tie is located in.
define_network!(Contact, Person, layers = { Household, Workplace }, data = RegionId);

context.add_edge_bidi(Contact::Workplace, alice, bob, marion)?;
```

An edge with other data keeps the region in a field of it. An edge with no
region is in no place: pass `None`, and only modifiers that do not name places
cover it. See
[layers and edges](modifiers.md#network-layers-and-edges) for the reads.

## Reporting by level

`regions_at(level)` lists every region of a level in the order they were made,
`region_position(region)` is a region's index in that list, and
`region_name(region)` is the key it was made with. Together they count by any
level in a plain `Vec`:

```rust
let counties = context.regions_at(Region::County);
let mut cases = vec![0; counties.len()];
for person in infected_people {
    let county = context.region_of(person, Region::County).unwrap();
    cases[context.region_position(county)] += 1;
}
for (county, count) in counties.iter().zip(cases) {
    println!("{},{count}", context.region_name(*county));
}
```

Other readers:

| Method                           | Returns                                              |
| -------------------------------- | ---------------------------------------------------- |
| `region_by_key(parent, key)`     | The region made with that key, if any                |
| `region_level(region)`           | Its level                                            |
| `region_parent(region)`          | The region it is directly inside, if any             |
| `region_at(region, level)`       | Itself or the region around it of that level         |
| `region_contains(outer, inner)`  | Whether `inner` is `outer` or inside it              |
| `entity_region(entity)`          | The exact region given to `entity`, if any           |

## Interventions by region

A [modifier set by property values](modifiers.md#modifiers-by-property-region-and-setting)
can be limited to the residents of some regions with `for_residents_of`, or to
attempts in setting groups or along network edges located in some regions with
`in_regions`. A region of any level can be named, and it covers everything
inside it:

```rust
// Residents of two counties who wear a mask are 40% as infectious.
context.set_modifier_for(
    with!(Person, WearsMask(true)),
    MaskMandate,
    TransmissionModifier::new()
        .infectiousness(0.4)
        .for_residents_of([marion, lake]),
);
```

## Limits

- Regions nest strictly. An area that crosses the nesting, such as a school
  district spanning two counties, cannot be expressed.
- The network does not store an edge's region for you: it is part of the
  edge data the model defines.
- There is no list of the people in a region (keep a property or an index of
  your own if needed). For setting groups, `setting_groups_in_region(setting,
  region)` returns every group of `setting` located in `region` or inside it.
