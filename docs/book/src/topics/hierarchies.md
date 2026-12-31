# Hierarchies

Models often group places into nested levels: schools inside school districts,
counties inside states, or clinics inside health zones. Sometimes boundaries
overlap, for example when a school district falls inside both a county and a
health zone.

Ixa lets you declare a hierarchy type with `define_hierarchy!` and populate its
places at runtime from a config file (`load_hierarchy`), a CSV line list
(`IdRegistry`), or direct `add_node` / `add_parent` calls, so you can answer
questions like:

- Is Lincoln High inside Marion County or the Central Health District?
- Which county does Lincoln High belong to?
- What policy applies here if a zone inherits rules from its parent?
- Which places sit inside a region that needs to close?

## Declaring a hierarchy

Declare the hierarchy schema with `define_hierarchy!`. Each place (or "node")
can carry whatever information your model needs, such as a name, code, or
policy value:

```rust
use ixa::prelude::*;

// Leveled hierarchy with per-node data:
define_hierarchy!(pub Region { State, County, Tract }, data = String);

// Unleveled hierarchy without extra data (defaults to `()`):
define_hierarchy!(pub Place);
```

`define_hierarchy!` generates a zero-sized entity struct (`Region`), a matching
ID type (`RegionId`), and when levels are listed, a 1-byte `Copy` enum
(`RegionLevel`, with `Serialize` and `Deserialize` implemented automatically)
plus constants like `Region::County` and `Region::Tract`.

You can store any Rust type in `data` (text names, numbers, structs, schedules,
or `Option`s), and update it later with `node_data_mut`. Because IDs like
`RegionId` are ordinary Ixa IDs, you can store them on a `Person` property or on
a network edge.

## Loading regions from JSON, TOML, or a CSV

In practice, regions usually come from a config file or synthetic population
table.

### JSON or TOML config (`HierarchyNode` and `load_hierarchy`)

`HierarchyNode\<H, K = String>` is a `serde`-serializable node specification
that works with JSON, TOML, YAML, or embedded inside a `define_global_property!`
config struct. Because `define_hierarchy!` implements `Serialize` and
`Deserialize` on the generated level enum, level names like `"County"` or
`"HealthZone"` map straight to your hierarchy levels.

`load_hierarchy` validates all IDs, levels, data, parent references, and
acyclicity before mutating the context, and returns an `IdRegistry\<K, HId>`
mapping each external key to its created ID.

**Nested tree in JSON** (for example, string FIPS codes that preserve leading
zeros):

```json
[
  {
    "id": "01",
    "level": "State",
    "data": "Alabama",
    "children": [
      {
        "id": "01001",
        "level": "County",
        "data": "Autauga County",
        "children": [
          { "id": "01001020100", "level": "Tract", "data": "Tract 201" }
        ]
      }
    ]
  }
]
```

```rust
define_hierarchy!(pub Region { State, County, Tract }, data = String);

let nodes: Vec<HierarchyNode<Region>> = serde_json::from_str(json)?;
let regions = context.load_hierarchy(nodes)?;
let autauga = regions.get("01001").unwrap();
```

**Flat or overlapping DAG in TOML** (nodes may appear in any order, and a node
can list multiple `parents`):

```toml
[[zones]]
id = "marion"
level = "County"
data = { name = "Marion County" }

[[zones]]
id = "central_health"
level = "HealthZone"
data = { name = "Central Health District", mask_factor = 0.6 }

[[zones]]
id = "northside"
level = "SchoolDistrict"
parents = ["marion", "central_health"]
data = { name = "Northside District" }

[[zones]]
id = "lincoln"
level = "School"
parents = ["northside"]
data = { name = "Lincoln High" }
```

```rust
#[derive(serde::Deserialize)]
struct ZoneData {
    name: String,
    #[serde(default)]
    mask_factor: Option<f64>,
}

define_hierarchy!(pub Zone {
    County,
    HealthZone,
    SchoolDistrict,
    School,
}, data = ZoneData);

#[derive(serde::Deserialize)]
struct Config {
    zones: Vec<HierarchyNode<Zone>>,
}

let config: Config = toml::from_str(toml_text)?;
let zones = context.load_hierarchy(config.zones)?;
```

- Omit `level` for unleveled hierarchies. Omit `data` when it is `()` or an
  `Option` (an omitted or `null` value loads as `None`); any other data type
  must be given for every node.
- Each call resolves ids only among its own nodes: load nodes that refer to
  each other in one call (chain the lists if they come from several files).
- Pass a second type parameter for non-string keys, such as
  `HierarchyNode\<Region, u32>` or a `serde`-deserializable FIPS code type.
- You can also combine `children` and `parents` on the same node.

### Population CSV line list (`IdRegistry`)

When reading a population file where each row carries region codes (such as
state, county, and tract FIPS codes, or prefix-sliced tract FIPS like
`&fips[..2]` and `&fips[..5]`), `IdRegistry::get_or_create_ref` creates each
region once on first sight and reuses its ID without allocating on hits:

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
    // Store `tract` on a person property.
}
```

You can discard the `IdRegistry` once loading finishes, or keep it in a
`Context` data plugin if policies later need to look up a region ID by its
external code.

If your level taxonomy itself is only known at runtime (rather than fixed in
`define_hierarchy!`), declare an unleveled hierarchy (`define_hierarchy!(pub Region, data = RegionData)`)
and store the runtime level tag in `RegionData`.

## Named levels and overlapping regions

Real-world boundaries often overlap instead of forming a strict tree:

```text
  Marion County    Central Health District    Hamilton County
        ^               ^           ^                ^
        |              /             \               |
  Northside District            Riverview District
          ^                        ^          ^
          |                       /            \
     Lincoln High          Oakridge Middle   Maple Elementary
```

When building nodes directly in Rust (for tests, synthetic setups, or custom
loaders), call `add_node` with the level constant (or the hierarchy marker
itself for unleveled hierarchies), the parent or parents (`None` for a
top-level node, `Some(parent)` for one parent, or an array for multiple
parents, as in `add_node(level, [parent_a, parent_b], data)`), and the node's
data. Use `add_parent(child, parent)` if you need to wire parent links after
nodes are already created:

```rust
impl ZoneData {
    fn named(name: &str) -> Self {
        Self { name: name.into(), mask_factor: None }
    }

    fn with_mask(name: &str, mask_factor: f64) -> Self {
        Self { name: name.into(), mask_factor: Some(mask_factor) }
    }
}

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

## Asking questions about a hierarchy

Once your hierarchy is built, you can check membership, look up an enclosing
level, list all nodes at a level, or inherit a setting from a parent region:

```rust
// 1. Check whether a place sits strictly inside a region (follows all parent paths).
// `has_ancestor` and `has_descendant` are strict: a node is not its own ancestor
// or descendant.
assert!(context.has_ancestor(lincoln_high, marion_county));
assert!(context.has_ancestor(lincoln_high, central_health));
assert!(context.has_descendant(marion_county, lincoln_high));
assert!(!context.has_ancestor(lincoln_high, lincoln_high));

// 2. Check a node's level or find the enclosing node at a given level
// (starts with the node itself, so `ancestor_at_level(lincoln_high, Zone::School)`
// returns `Some(lincoln_high)`).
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

// 4. Inherit a value from the nearest node that sets one, starting with
// `lincoln_high` itself and walking up to `Central Health District`.
let mask_factor = context
    .ancestors(lincoln_high)
    .into_iter()
    .find_map(|zone| context.node_data(zone).mask_factor)
    .unwrap_or(1.0);
assert_eq!(mask_factor, 0.6);
// `ancestors` returns an entity set that includes the starting node itself, so
// `ancestors(node).contains(node)` is `true` even though
// `has_ancestor(node, node)` is `false`.
assert!(context.ancestors(lincoln_high).contains(lincoln_high));
assert!(context.ancestors(lincoln_high).contains(central_health));

// 5. List a region itself and all of its descendants (moving downward).
let inside_health_district = context.descendants(central_health);
assert!(inside_health_district.contains(&central_health));
assert!(inside_health_district.contains(&lincoln_high));
```

> **Note on self-inclusion:** `has_ancestor` and `has_descendant` are strict
> (`has_ancestor(node, node)` and `has_descendant(node, node)` are `false`),
> whereas the traversal methods (`ancestors`, `ancestor_at_level`,
> `ancestors_at_level`, and `descendants`) include `node` itself
> (`ancestors(node).contains(node)` is `true`). Including `node` lets
> inheritance lookups and level queries check the starting node first before
> walking upward.

## One hierarchy or several?

You have two ways to model overlapping boundaries:

- **One shared hierarchy** (like `Zone` above): great when jurisdictions connect
  in a single map (schools -> districts -> counties and health zones). A place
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
```

## Quick reference

| Macro or method | What it does |
| --------------- | ------------ |
| `define_hierarchy!(pub H [, data = T])` | Declares an unleveled hierarchy `H` and ID type `HId` |
| `define_hierarchy!(pub H { L1, L2, ... } [, data = T])` | Declares a leveled hierarchy `H`, level enum `HLevel`, and ID type `HId` |
| `context.load_hierarchy(nodes)` | Validates and loads a list or tree of `HierarchyNode\<H, K>` (from JSON, TOML, etc.) into an `IdRegistry\<K, HId>` |
| `context.add_node(level, parents, data)` | Creates a node at `level` with no parent (`None`), one parent (`Some(p)`), or multiple parents (an array, as in `context.add_node(level, [p1, p2], data)`) |
| `context.add_parent(child, parent)` | Links an existing `parent` above an existing `child` (idempotent; panics on cycles) |
| `context.node_level(node)` | Returns the level of `node` |
| `context.node_data(node)` / `context.node_data_mut(node)` | Reads or updates the data stored on `node` |
| `context.parent_of(node)` | Returns the first direct parent of `node`, or `None` if it is a top-level node |
| `context.parents_of(node)` | Returns all direct parents of `node` |
| `context.ancestors(node)` | Returns the set of `node` itself and all of its ancestors (`ancestors(node).contains(node)` is `true`); iterating it starts at `node` and moves upward |
| `context.ancestor_at_level(node, level)` | Returns the first node in `context.ancestors(node)` at `level`, if any |
| `context.ancestors_at_level(node, level)` | Iterates over every node in `context.ancestors(node)` at `level` (for multi-parent DAGs) |
| `context.nodes_at_level(level)` | Returns every node created at `level`, in creation order |
| `context.has_ancestor(node, ancestor)` | Returns `true` if `ancestor` is strictly above `node` through any chain of parents (`has_ancestor(node, node)` is `false`) |
| `context.has_descendant(node, descendant)` | Returns `true` if `descendant` is strictly below `node` through any chain of children (`has_descendant(node, node)` is `false`) |
| `context.children(parent)` | Returns the direct children of `parent` |
| `context.descendants(node)` | Returns `node` itself and all of its descendants in deduplicated breadth-first order, starting at `node` and moving downward |
