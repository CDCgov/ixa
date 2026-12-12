# Hierarchies

Models often group places into nested levels: schools inside school districts,
counties inside states, or clinics inside health zones. Sometimes boundaries
overlap, for example when a school district falls inside both a county and a
health zone.

Ixa lets you define these relationships with `define_hierarchy!` and build them
inline with `hierarchy!` (or programmatically with `add_node`), so you can
answer questions like:

- Is Lincoln High inside Marion County or the Central Health District?
- Which county does Lincoln High belong to?
- What policy applies here if a zone inherits rules from its parent?
- Which places sit inside a region that needs to close?

## Creating a simple hierarchy

Declare a hierarchy with `define_hierarchy!`. Each place (or "node") can carry
whatever information your model needs, such as a name or a policy value:

```rust
use ixa::prelude::*;

define_hierarchy!(pub Region, data = String);

let mut context = Context::new();
hierarchy!(&mut context, Region {
    indiana("Indiana".into()) {
        marion("Marion County".into()) {
            tract_1("Tract 1".into()),
            tract_2("Tract 2".into()),
        },
        hamilton("Hamilton County".into()),
    },
});

assert!(context.hierarchy_contains(indiana, tract_1));
assert_eq!(context.node_data(marion), "Marion County");
```

`define_hierarchy!(pub Region, data = String)` creates the `Region` hierarchy
and a matching ID type `RegionId`. `hierarchy!` expands to `add_node` calls and
binds `indiana`, `marion`, `tract_1`, `tract_2`, and `hamilton` as local
`RegionId` variables.

If you do not need to store any data on each node, omit `, data = ...` and the
`(...)` data expressions:

```rust
define_hierarchy!(pub Region);

let mut context = Context::new();
hierarchy!(&mut context, Region {
    indiana {
        marion { tract_1, tract_2 },
        hamilton,
    },
});
```

You can store any Rust type in `data` (text names, numbers, structs, schedules,
or `Option`s), and you can update it later with `node_data_mut`. Because IDs
like `RegionId` are ordinary Ixa IDs, you can store them on a `Person` property,
on a [setting group](core-epi/settings.md#group-data-and-hierarchies), or on a
network edge.

## Named levels and overlapping regions

Most spatial hierarchies have named levels (such as counties, health zones,
school districts, and schools), and real-world boundaries often overlap instead
of forming a strict tree:

```text
  Marion County    Central Health District    Hamilton County
        ^               ^           ^                ^
        |              /             \               |
  Northside District            Riverview District
          ^                        ^          ^
          |                       /            \
     Lincoln High          Oakridge Middle   Maple Elementary
```

Declare levels directly inside `define_hierarchy!` using `{ Level1, Level2, ... }`.
That generates a zero-sized entity struct `Zone` (with `ZoneId`), a `Copy`
enum `ZoneLevel` (1 byte per node), and level constants `Zone::County`,
`Zone::School`, and so on, so you do not need to define a separate `ZoneKind`
enum or store it in your data struct. In `hierarchy!`, tag each node with
`: Level` and pass multiple parents in brackets `[parent_1, parent_2]`:

```rust
struct ZoneData {
    name: String,
    mask_factor: Option<f64>,
}

impl ZoneData {
    fn named(name: &str) -> Self {
        Self { name: name.into(), mask_factor: None }
    }

    fn with_mask(name: &str, mask_factor: f64) -> Self {
        Self { name: name.into(), mask_factor: Some(mask_factor) }
    }
}

define_hierarchy!(pub Zone {
    County,
    HealthZone,
    SchoolDistrict,
    School,
}, data = ZoneData);

let mut context = Context::new();
hierarchy!(&mut context, Zone {
    marion_county: County(ZoneData::named("Marion County")),
    central_health: HealthZone(ZoneData::with_mask("Central Health District", 0.6)),
    hamilton_county: County(ZoneData::named("Hamilton County")),

    northside_district: SchoolDistrict(ZoneData::named("Northside District"))
        [marion_county, central_health] {
        lincoln_high: School(ZoneData::named("Lincoln High")),
    },
    riverview_district: SchoolDistrict(ZoneData::named("Riverview District"))
        [central_health, hamilton_county] {
        oakridge_middle: School(ZoneData::named("Oakridge Middle")),
        maple_elementary: School(ZoneData::named("Maple Elementary")),
    },
});
```

Ixa checks both parent paths automatically, so `lincoln_high` counts as being
inside `northside_district`, `marion_county`, and `central_health`.

You can also combine nesting with extra parents in brackets: a node inside
`marion_county { northside_district: SchoolDistrict [central_health] { ... } }`
gets both `marion_county` (from nesting) and `central_health` (from brackets).

When building nodes dynamically in loops rather than inline, call `add_node`
directly with the level variant (or the hierarchy marker for unleveled
hierarchies):

```rust
let marion_county = context.add_node(Zone::County, None, ZoneData::named("Marion County"));
let central_health = context.add_node(
    Zone::HealthZone,
    None,
    ZoneData::with_mask("Central Health District", 0.6),
);
let northside_district = context.add_node(
    Zone::SchoolDistrict,
    [marion_county, central_health],
    ZoneData::named("Northside District"),
);
let lincoln_high = context.add_node(
    Zone::School,
    Some(northside_district),
    ZoneData::named("Lincoln High"),
);
```

## Asking questions about a hierarchy

Once your hierarchy is built, you can check membership, look up an enclosing
level, list all nodes at a level, or inherit a setting from a parent region:

```rust
// 1. Check whether a place falls inside a region (follows all parent paths).
assert!(context.hierarchy_contains(marion_county, lincoln_high));
assert!(context.hierarchy_contains(central_health, lincoln_high));

// 2. Check a node's level or find the enclosing ancestor at a given level.
assert_eq!(context.node_level(lincoln_high), Zone::School);
assert_eq!(
    context.ancestor_at_level(lincoln_high, Zone::County),
    Some(marion_county)
);
assert_eq!(
    context.ancestor_at_level(lincoln_high, Zone::HealthZone),
    Some(central_health)
);

// 3. List every node at a given level (in creation order).
assert_eq!(
    context.nodes_at_level(Zone::School),
    vec![lincoln_high, oakridge_middle, maple_elementary]
);

// 4. Inherit a value from the nearest parent that sets one (Central Health District).
let mask_factor = context
    .ancestors(lincoln_high)
    .find_map(|zone| context.node_data(zone).mask_factor)
    .unwrap_or(1.0);
assert_eq!(mask_factor, 0.6);

// 5. List everything inside a region (the region itself and all descendants).
let inside_health_district = context.subtree(central_health);
assert!(inside_health_district.contains(&lincoln_high));
```

## One hierarchy or several?

You have two ways to model overlapping boundaries:

- **One shared hierarchy** (like `Zone` above): great when jurisdictions connect
  in a single map (schools -> districts -> counties and health zones). A setting
  only needs to store one `ZoneId`.
- **Separate hierarchies**: great when taxonomies are independent and you want
  distinct ID types so you cannot mix them up by mistake:

```rust
define_hierarchy!(pub HealthZone);
define_hierarchy!(pub SchoolZone);
define_hierarchy!(pub County);

#[derive(Default)]
struct PlaceData {
    health_zone: Option<HealthZoneId>,
    school_zone: Option<SchoolZoneId>,
    county: Option<CountyId>,
}

define_settings!(pub Setting for Person {
    Household,
    School,
    Community,
}, data = PlaceData);
```

## Loading regions from a CSV or data file

When reading a population file where regions are identified by codes (such as
FIPS codes or zone names), you usually want to create each region once the first
time you see its code and reuse that ID for every row after.

`IdRegistry` handles that lookup for you during setup, and you can discard it
once loading finishes:

```rust
define_hierarchy!(pub Region { State, County }, data = String);

let mut regions: IdRegistry<(Option<RegionId>, String), RegionId> = IdRegistry::new();

// Creates "18" the first time, then returns the same ID on later rows.
let state = regions.get_or_create(&mut context, (None, "18".into()), |ctx| {
    ctx.add_node(Region::State, None, "18".into())
});
let marion = regions.get_or_create(&mut context, (Some(state), "18097".into()), |ctx| {
    ctx.add_node(Region::County, Some(state), "18097".into())
});
```

`IdRegistry` works for setting groups too (for example, looking up a household
ID by string key with `get_or_create_ref`), and supports `insert` / `contains_key`
when kept in a `Context` data plugin.

## Quick reference

| Macro or method | What it does |
| --------------- | ------------ |
| `define_hierarchy!(pub H [, data = T])` | Declares an unleveled hierarchy `H` and ID type `HId` |
| `define_hierarchy!(pub H { L1, L2, ... } [, data = T])` | Declares a leveled hierarchy `H`, level enum `HLevel`, and ID type `HId` |
| `hierarchy!(&mut ctx, H { ... })` | Builds a tree or DAG inline and binds each node's `HId` to a local variable |
| `add_node(level, parents, data)` | Creates a node at `level` with no parent (`None`), one parent (`Some(p)`), or multiple parents (`[p1, p2]`) |
| `add_parent(child, parent)` | Links an existing `parent` above an existing `child` (idempotent; panics on cycles) |
| `node_level(node)` | Returns the level of `node` |
| `node_data(node)` / `node_data_mut(node)` | Reads or updates the data stored on `node` |
| `parent_of(node)` | Returns the first direct parent of `node`, or `None` if it is a top-level node |
| `parents_of(node)` | Returns all direct parents of `node` |
| `ancestors(node)` | Walks `node` and all of its parents, grandparents, and so on |
| `ancestor_at_level(node, level)` | Returns the first node in `ancestors(node)` at `level`, if any |
| `ancestors_at_level(node, level)` | Iterates over every node in `ancestors(node)` at `level` (for multi-parent DAGs) |
| `nodes_at_level(level)` | Returns every node created at `level`, in creation order |
| `hierarchy_contains(ancestor, node)` | Returns `true` if `node` is inside `ancestor` (or equal to it) |
| `children(parent)` | Returns the direct children of `parent` |
| `subtree(root)` | Returns `root` and every node underneath it |
