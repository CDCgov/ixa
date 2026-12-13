# ADR-0010: Restrict `Eq + Hash` to indexable properties

| Field | Value |
| --- | --- |
| Decision date | 2026-06-15 (merge of PR #937) |
| Recorded | 2026-07-29 |
| Status | Accepted |
| GitHub issue | [#909](https://github.com/CDCgov/ixa/issues/909) |
| Pull requests | [#927](https://github.com/CDCgov/ixa/pull/927), [#937](https://github.com/CDCgov/ixa/pull/937) |

## Summary

Ixa stopped requiring every property value to implement `Eq` and `Hash`.
`Property\<E>` retained only the capabilities needed for storage, events,
derived computation, and linear query scans, while a new
`IndexableProperty\<E>` marker expressed the additional `Eq + Hash` capability
required by hash-map-backed property indexes.

Index creation APIs required `IndexableProperty\<E>`, but ordinary query APIs
continued to accept any `Property\<E>` and fell back to scanning when no index
existed. This allowed unindexed properties containing values such as plain
`f32` or `f64` without forcing artificial equality and hashing semantics merely
to participate in the property system.

## Context

After [ADR-0009](0009-key-indexes-by-concrete-property-values.md), full and
value-count indexes were keyed directly by the concrete property value `P`:

```text
HashMap<P, IndexSet<EntityId<E>>>
HashMap<P, usize>
```

Those maps legitimately required `P: Eq + Hash`. The general property trait,
however, inherited from `AnyProperty`, which imposed
`Copy + Debug + PartialEq + Eq + Hash + 'static` on every property whether or
not an index was ever created.

Most property behavior did not need the stronger bounds. Column storage and
events copied values, derived-property evaluation returned them, and unindexed
queries compared them with `PartialEq`. Requiring `Eq + Hash` globally made the
property abstraction claim a capability that many callers never used.

Floating-point properties exposed the practical cost. Rust's `f32` and `f64`
implement `PartialEq` but not `Eq` or `Hash` because values such as NaN do not
have ordinary equivalence semantics. Before this decision, even an unindexed
floating-point property needed a wrapper or generated/manual equality and
hashing implementations.

The immediately preceding changes in the same PR had removed shared index
ownership ([ADR-0008](0008-give-properties-concrete-index-ownership.md)) and
canonical key types
([ADR-0009](0009-key-indexes-by-concrete-property-values.md)). Those changes
made the true capability boundary visible: a concrete index required
hash-compatible `P` values, while the concrete property store itself did not.

## Decision

Ixa split general property requirements from index-key requirements.

### General properties

The `AnyProperty` trait was removed. `Property\<E>` directly required:

```rust
Copy + Debug + PartialEq + 'static
```

These bounds applied to non-derived and derived properties regardless of
whether they could be indexed.

### Indexable properties

Ixa introduced the entity-specific marker trait:

```rust
pub trait IndexableProperty<E: Entity>:
    Property<E> + Eq + Hash {}
```

A blanket implementation made every `Property\<E> + Eq + Hash` automatically
an `IndexableProperty\<E>`. The trait remained generic over `E` because the same
Rust value type could implement `Property` differently for different entity
types.

`ContextEntitiesExt::index_property` and `index_property_counts`, property-store
index construction, and the concrete `FullIndex` and `ValueCountIndex`
implementations required `P: IndexableProperty\<E>`. Attempting to index a
property without `Eq + Hash` therefore failed at compile time.

Normal add, get, set, event, derived-property, and query APIs remained bounded
by `P: Property\<E>`. A non-indexable property could be queried through the
existing linear scan path.

Other features that used hash-map keys retained their own stronger bounds.
Value-change counters, for example, continued to require hash-compatible
property and stratum values. Where the implementation wrote such a bound as
`IndexableProperty`, as shorthand for `Property + Eq + Hash`, the property did
not have to be indexed.

### Optional typed index implementations

The property store needed to compile for every `P: Property\<E>` without
requiring that an index implementation for `P` also compile. The earlier
`PropertyIndex\<E, P>` enum embedded `FullIndex\<E, P>` and
`ValueCountIndex\<E, P>` variants directly, which propagated their key bounds
into the store's type.

Ixa replaced that enum with a typed `PropertyIndex\<E, P>` interface and stored:

```rust
Option<Box<dyn PropertyIndex<E, P>>>
```

`None` represented an unindexed property. Concrete full and value-count index
types implemented the interface only when `P: IndexableProperty\<E>`, and were
boxed only by APIs carrying that bound. Existing-index lookup and property
change paths could remain generic over `P: Property\<E>`: they returned
unsupported or did nothing when the optional index was absent, and delegated
through the typed trait object when it was present.

The trait object erased which index implementation was installed, not the
property type. It deliberately remained `dyn PropertyIndex\<E, P>` because index
operations consumed typed `&P` values.

### Query-source identity without hashing

Property-backed `EntitySet` sources had recognized equivalent sources by a hash
of the logical query value: before PR #937 a hash of the canonical value, and
after the canonical-value removal a hash computed in component `TypeId` order.
That would have preserved a hidden `Hash` requirement on every property.

Ixa removed the hash-based source ID. A type-erased property source instead
exposed its logical representative property ID and query parts. Equality
reconstructed the typed property value through
`Property::value_from_query_parts` and compared it with `PartialEq`. This
preserved equivalent multi-property routing without requiring unindexed query
values to be hashable.

### Macro behavior

The property-definition macros continued to derive or generate `Eq` and `Hash`
by default so common properties remained indexable without extra boilerplate.
Callers could use `impl_eq_hash = neither` for non-indexable types.

PR #927 had already added standalone `impl_property_eq!`,
`impl_property_hash!`, and `impl_property_eq_hash!` helpers for manually
declared types that needed Ixa's generated semantics. With these helpers,
authors could make such types indexable when `Eq` and `Hash` could not be
derived, while ordinary properties needed neither trait.

## Rationale

Trait bounds should describe capabilities actually required at an API
boundary. `PartialEq` was fundamental to property queries, but `Eq + Hash`
belonged to hash-map indexing. Moving the stronger requirement to index
construction made invalid combinations fail statically without burdening
unrelated property behavior.

The marker trait gave public and internal APIs one clear name for the
capability while retaining ordinary Rust blanket-implementation behavior. It
did not introduce methods or a second property model.

The optional typed trait object contained the stronger bound at construction
time. It avoided making all `PropertyValueStoreCore\<E, P>` instantiations
indexable and preserved typed `P` operations after dynamic dispatch. This was a
more focused erasure boundary than erasing the property type itself.

Replacing hash-based logical-source identity with value reconstruction also
matched the semantics more directly. Source equality compared logical query
values instead of treating a hash as identity, and it relied only on the
`PartialEq` capability every property already needed.

## Consequences

- Unindexed properties could contain plain floating-point values or other
  `PartialEq` types without implementing `Eq` or `Hash`.
- Indexability became a compile-time capability expressed at index creation.
- Unindexed query semantics and linear scanning remained available for all
  properties.
- `AnyProperty` disappeared, and the common property requirements became
  visible directly on `Property\<E>`.
- Enabled indexes required a heap allocation and dynamic dispatch through a
  typed trait object. Unindexed stores carried an empty optional pointer rather
  than an enum with concrete index variants.
- Property-backed source comparison reconstructed and compared logical values
  instead of comparing precomputed hashes.
- Most macro-defined properties remained indexable by default. Authors had to
  opt out when `Eq + Hash` was unwanted or invalid, so the public convenience
  default was broader than the minimum `Property\<E>` contract.
- Indexable floating-point properties still required an explicit semantic
  choice: generated bitwise behavior, a manual implementation, or a wrapper
  type such as `OrderedFloat`.
- Hash-based features other than indexing retained appropriate local
  `Eq + Hash` bounds.

This was the third decision in the sequence delivered by PR #937. It depended on
[ADR-0008](0008-give-properties-concrete-index-ownership.md) aligning indexes
with concrete property stores and
[ADR-0009](0009-key-indexes-by-concrete-property-values.md) making `P` the
concrete index key. All three decisions merged together in PR #937.

## Alternatives considered

### Keep `Eq + Hash` on every property

This preserved a simpler uniform bound and avoided boxing index
implementations. It was rejected because it imposed hash-key semantics on
properties that were only stored, compared, or scanned and made ordinary
floating-point properties unnecessarily difficult to define.

### Reintroduce a separate canonical index-key type

A hashable associated key type could have allowed non-hashable property values
to be indexed through a transformed representation.
[ADR-0009](0009-key-indexes-by-concrete-property-values.md) had removed that
API because its conversion and macro complexity had no demonstrated use beyond
multi-property normalization. Reintroducing it would solve a different problem
than allowing genuinely unindexed properties to have weaker bounds.

### Require `Eq + Hash` on the property store but not the public trait

Moving the bounds off `Property\<E>` without changing
`PropertyValueStoreCore\<E, P>` would not work: every registered property creates
a store, including properties that can never satisfy the index variants'
bounds. The optional boxed interface was chosen to keep the store itself
available for any `Property\<E>`.

### Erase the property type from indexes

A fully type-erased `dyn PropertyIndex\<E>` could hide more bounds, but insertion,
removal, and lookup operate on concrete `&P` values. Keeping `P` in
`dyn PropertyIndex\<E, P>` retained static value typing and erased only the
choice between full and value-count index implementations.

### Keep hash-based property-source identity

This would have left an indirect `Hash` requirement on unindexed query values
or required a separate optional hashing mechanism. Comparing reconstructed
logical values used the already-required `PartialEq`, preserved multi-property
equivalence, and avoided treating hash collisions as equality.

## References

- [Issue #909: Split Property/IndexableProperty](https://github.com/CDCgov/ixa/issues/909)
- [PR #927: Add user-facing property equality and hashing helpers](https://github.com/CDCgov/ixa/pull/927)
- [PR #937: Replace universal `Property: Eq + Hash` constraint with `IndexableProperty`](https://github.com/CDCgov/ixa/pull/937)
- [ADR-0008: Give each property concrete index ownership](0008-give-properties-concrete-index-ownership.md)
- [ADR-0009: Key indexes by concrete property values](0009-key-indexes-by-concrete-property-values.md)
