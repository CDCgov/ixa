# Hierarchies

Models often group places into nested levels: schools inside school districts,
counties inside states, or clinics inside health zones. Sometimes boundaries
overlap, for example when a school district falls inside both a county and a
health zone.

Ixa lets you define these relationships with `define_hierarchy!`, so you can
answer questions like:

- Is Lincoln High inside Marion County or the Central Health District?
- Which county does Lincoln High belong to?
- What policy applies here if a zone inherits rules from its parent?
- Which places sit inside a region that needs to close?

## Creating a simple hierarchy

Start by declaring a hierarchy with `define_hierarchy!`. Each place (or "node")
can carry whatever information your model needs, such as a name or a policy
value:

```rust
use ixa::prelude::*;

define_hierarchy!(pub Region, data = String);

let mut context = Context::new();

// Top-level regions have no parent (`None`).
let indiana = context.add_node(Region, None, "Indiana".into());

// Child regions pass their parent with `Some(...)`.
let marion = context.add_node(Region, Some(indiana), "Marion County".into());
let tract_1 = context.add_node(Region, Some(marion), "Tract 1".into());

assert!(context.hierarchy_contains(indiana, tract_1));
assert_eq!(context.node_data(marion), "Marion County");
```

`define_hierarchy!(pub Region, data = String)` creates the `Region` hierarchy
and a matching ID type `RegionId`. If you do not need to store any data on each
node, you can omit `, data = ...`:

```rust
define_hierarchy!(pub Region);
let indiana = context.add_node(Region, None, ());
```

You can store any Rust type in `data` (text names, numbers, structs, schedules,
or `Option`s), and you can update it later with `node_data_mut`. Because IDs
like `RegionId` are ordinary Ixa IDs, you can store them on a `Person` property,
on a [setting group](core-epi/settings.md#group-data-and-hierarchies), or on a
network edge.

## Overlapping regions (multiple parents)

Real-world boundaries do not always form a single neat tree. For example, a
school district might sit inside both a county and a health zone:

```text
  Marion County    Central Health District    Hamilton County
        ^               ^           ^                ^
        |              /             \               |
  Northside District            Riverview District
          ^                        ^          ^
          |                       /            \
     Lincoln High          Oakridge Middle   Maple Elementary
```

To give a node more than one parent, pass a list `[parent_1, parent_2]` to
`add_node`:

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoneKind {
    County,
    HealthZone,
    SchoolDistrict,
    School,
}

struct ZoneData {
    name: String,
    kind: ZoneKind,
    mask_factor: Option<f64>,
}

define_hierarchy!(pub Zone, data = ZoneData);

let mut context = Context::new();
let marion_county = context.add_node(
    Zone,
    None,
    ZoneData {
        name: "Marion County".into(),
        kind: ZoneKind::County,
        mask_factor: None,
    },
);
let central_health = context.add_node(
    Zone,
    None,
    ZoneData {
        name: "Central Health District".into(),
        kind: ZoneKind::HealthZone,
        mask_factor: Some(0.6),
    },
);

// Northside District belongs to both Marion County and Central Health District.
let northside_district = context.add_node(
    Zone,
    [marion_county, central_health],
    ZoneData {
        name: "Northside District".into(),
        kind: ZoneKind::SchoolDistrict,
        mask_factor: None,
    },
);
let lincoln_high = context.add_node(
    Zone,
    Some(northside_district),
    ZoneData {
        name: "Lincoln High".into(),
        kind: ZoneKind::School,
        mask_factor: None,
    },
);
```

Ixa checks both parent paths automatically, so `lincoln_high` counts as being
inside `northside_district`, `marion_county`, and `central_health`.

## Asking questions about a hierarchy

Once your hierarchy is built, you can check membership, look up an enclosing
region, or inherit a setting from a parent region:

```rust
// 1. Check whether a place falls inside a region (follows all parent paths).
assert!(context.hierarchy_contains(marion_county, lincoln_high));
assert!(context.hierarchy_contains(central_health, lincoln_high));

// 2. Find the county that contains Lincoln High.
let county = context.find_ancestor(lincoln_high, |ctx, zone| {
    ctx.node_data(zone).kind == ZoneKind::County
});
assert_eq!(county, Some(marion_county));

// 3. Inherit a value from the nearest parent that sets one (Central Health District).
let mask_factor = context
    .ancestors(lincoln_high)
    .find_map(|zone| context.node_data(zone).mask_factor)
    .unwrap_or(1.0);
assert_eq!(mask_factor, 0.6);

// 4. List everything inside a region (the region itself and all descendants).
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
define_hierarchy!(pub County, data = String);

let mut counties: IdRegistry<(Option<CountyId>, String), CountyId> = IdRegistry::new();

// Creates "18" the first time, then returns the same ID on later rows.
let state = counties.get_or_create(&mut context, (None, "18".into()), |ctx| {
    ctx.add_node(County, None, "18".into())
});
let marion = counties.get_or_create(&mut context, (Some(state), "18097".into()), |ctx| {
    ctx.add_node(County, Some(state), "18097".into())
});
```

`IdRegistry` works for setting groups too (for example, looking up a household
ID by string key with `get_or_create_ref`).

## Quick reference

| Method | What it does |
| ------ | ------------ |
| `add_node(H, parents, data)` | Creates a node with no parent (`None`), one parent (`Some(p)`), or multiple parents (`[p1, p2]`) |
| `node_data(node)` / `node_data_mut(node)` | Reads or updates the data stored on `node` |
| `parent_of(node)` | Returns the first direct parent of `node`, or `None` if it is a top-level node |
| `parents_of(node)` | Returns all direct parents of `node` |
| `set_parent(child, parent)` | Replaces `child`'s parents with `parent` (errors if it would create a loop) |
| `add_parent(child, parent)` | Adds another parent to `child` (errors if it would create a loop) |
| `remove_parent(child, parent)` | Removes `parent` from `child` |
| `ancestors(node)` | Walks `node` and all of its parents, grandparents, and so on |
| `hierarchy_contains(ancestor, node)` | Returns `true` if `node` is inside `ancestor` (or equal to it) |
| `find_ancestor(node, check)` | Finds the first ancestor matching `check` |
| `children(parent)` | Returns the direct children of `parent` |
| `subtree(root)` | Returns `root` and every node underneath it |
