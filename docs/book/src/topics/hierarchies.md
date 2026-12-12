# Hierarchies

Models often group places into nested levels: schools inside school districts,
counties inside states, or clinics inside health zones. Sometimes boundaries
overlap, for example when a school district falls inside both a county and a
health zone.

Ixa lets you declare a hierarchy type with `define_hierarchy!` and populate its
places at runtime with `add_node` and `add_parent`, so you can answer questions
like:

- Is Lincoln High inside Marion County or the Central Health District?
- Which county does Lincoln High belong to?
- What policy applies here if a zone inherits rules from its parent?
- Which places sit inside a region that needs to close?

## Declaring a hierarchy and adding nodes

Declare the hierarchy schema with `define_hierarchy!`. Each place (or "node")
can carry whatever information your model needs, such as a name, code, or
policy value:

```rust
use ixa::prelude::*;

define_hierarchy!(pub Region, data = String);

let mut context = Context::new();
let indiana = context.add_node(Region, None, "Indiana".to_string());
let marion = context.add_node(Region, Some(indiana), "Marion County".to_string());
let tract_1 = context.add_node(Region, Some(marion), "Tract 1".to_string());
let hamilton = context.add_node(Region, Some(indiana), "Hamilton County".to_string());

assert!(context.hierarchy_contains(indiana, tract_1));
assert!(!context.hierarchy_contains(hamilton, tract_1));
assert_eq!(context.node_data(marion), "Marion County");
```

`define_hierarchy!(pub Region, data = String)` creates the `Region` hierarchy
marker and a matching ID type `RegionId`. `add_node` takes the level (the
hierarchy marker itself when unleveled), the parent or parents (`None` for a
root, `Some(parent)` for one parent, or `[parent_a, parent_b]` for multiple
parents), and the node's data.

If you do not need to store any data on each node, omit `, data = ...` and pass
`()` to `add_node`:

```rust
define_hierarchy!(pub Region);

let mut context = Context::new();
let indiana = context.add_node(Region, None, ());
let marion = context.add_node(Region, Some(indiana), ());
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
enum or store it in your data struct. Pass the level constant and any number of
parents to `add_node`:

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
let marion_county = context.add_node(Zone::County, None, ZoneData::named("Marion County"));
let central_health = context.add_node(
    Zone::HealthZone,
    None,
    ZoneData::with_mask("Central Health District", 0.6),
);
let hamilton_county = context.add_node(Zone::County, None, ZoneData::named("Hamilton County"));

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

let riverview_district = context.add_node(
    Zone::SchoolDistrict,
    [central_health, hamilton_county],
    ZoneData::named("Riverview District"),
);
let oakridge_middle = context.add_node(
    Zone::School,
    Some(riverview_district),
    ZoneData::named("Oakridge Middle"),
);
let maple_elementary = context.add_node(
    Zone::School,
    Some(riverview_district),
    ZoneData::named("Maple Elementary"),
);
```

Ixa checks both parent paths automatically, so `lincoln_high` counts as being
inside `northside_district`, `marion_county`, and `central_health`.

## Loading regions from a CSV or config file

In practice, regions usually come from a synthetic population table or a config
file rather than hardcoded calls.

### Line list with nested codes

When reading a population file where each row carries region codes (such as
state, county, and tract FIPS codes), you want to create each region once the
first time you see its code and reuse that ID on every row after.

`IdRegistry` handles that lookup during setup. Using `get_or_create_ref` borrows
the string slice on hits and only allocates an owned `String` key the first time
a code appears:

```rust
define_hierarchy!(pub Region { State, County, Tract }, data = String);

let mut states: IdRegistry<String, RegionId> = IdRegistry::new();
let mut counties: IdRegistry<String, RegionId> = IdRegistry::new();
let mut tracts: IdRegistry<String, RegionId> = IdRegistry::new();

for row in rows {
    let state = states.get_or_create_ref(&mut context, &row.state_fips, |ctx| {
        ctx.add_node(Region::State, None, row.state_fips.clone())
    });
    let county = counties.get_or_create_ref(&mut context, &row.county_fips, |ctx| {
        ctx.add_node(Region::County, Some(state), row.county_fips.clone())
    });
    let tract = tracts.get_or_create_ref(&mut context, &row.tract_fips, |ctx| {
        ctx.add_node(Region::Tract, Some(county), row.tract_fips.clone())
    });
    // Store `tract` on a person property or setting group data.
}
```

### Separate node and parent tables (arbitrary order)

When a config file lists places and parent relationships separately (or children
can appear before parents), create every node with `None` parents in a first
pass, then link them with `add_parent`:

```rust
let mut by_code: IdRegistry<String, ZoneId> = IdRegistry::new();

for entry in config.zones {
    let level = match entry.level.as_str() {
        "county" => Zone::County,
        "health_zone" => Zone::HealthZone,
        "school_district" => Zone::SchoolDistrict,
        "school" => Zone::School,
        other => panic!("unknown zone level: {other}"),
    };
    let id = context.add_node(level, None, ZoneData::named(&entry.name));
    by_code.insert(entry.code, id);
}

for link in config.parent_links {
    let child = by_code.get(&link.child).expect("unknown child code");
    let parent = by_code.get(&link.parent).expect("unknown parent code");
    context.add_parent(child, parent); // idempotent; panics on cycles
}
```

You can discard the `IdRegistry` once loading finishes, or keep it in a
`Context` data plugin if policies later need to look up a region ID by its
external code. `IdRegistry` also works for setting groups (for example, mapping
a household ID string to a `SettingGroupId`).

If your level taxonomy itself is only known at runtime (rather than fixed in
`define_hierarchy!`), declare an unleveled hierarchy (`define_hierarchy!(pub Region, data = RegionData)`)
and store the runtime level tag in `RegionData`.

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

## Quick reference

| Macro or method | What it does |
| --------------- | ------------ |
| `define_hierarchy!(pub H [, data = T])` | Declares an unleveled hierarchy `H` and ID type `HId` |
| `define_hierarchy!(pub H { L1, L2, ... } [, data = T])` | Declares a leveled hierarchy `H`, level enum `HLevel`, and ID type `HId` |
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
