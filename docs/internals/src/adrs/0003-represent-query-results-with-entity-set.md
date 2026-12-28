# ADR-0003: Represent query results with `EntitySet`

| Field | Value |
| --- | --- |
| Decision date | 2026-02-27 (merge of PR #786) |
| Recorded | 2026-07-29 |
| Status | Accepted |
| GitHub issue | [#746](https://github.com/CDCgov/ixa/issues/746) |
| Pull requests | [#745](https://github.com/CDCgov/ixa/pull/745), [#786](https://github.com/CDCgov/ixa/pull/786) |

## Summary

Ixa made `EntitySet\<E>` the public representation of reusable entity-query
results and retained `EntitySetIterator\<E>` as the streaming execution form.
An `EntitySet` represented a lazy set expression over entity IDs rather than an
eagerly materialized collection. It supported membership tests, iteration, and
composition through union, intersection, and difference while hiding whether
its leaves came from the population, an index, or property-backed filtering.

This separated the meaning of a query from the representation and execution of
its result: `Query` described what should match, `EntitySet` represented the
resulting set, and `EntitySetIterator` executed the expression lazily.

## Context

Before this decision, the public query path was centered on iteration.
`QueryResultIterator` streamed matching entity IDs, while
`with_query_results` could expose the concrete `IndexSet` used by an indexed
query. The latter did not generalize well: future indexes could use different
containers, and an unindexed query had to realize a complete result merely to
provide the same callback-shaped API.

The underlying query sources were already broader than queries themselves.
Population ranges, index buckets, and property-backed sources all had set-like
semantics: they could test membership and iterate unique entity IDs. The
precursor change in PR #745 moved these types into the `entity_set` module and
renamed `QueryResultIterator` to `EntitySetIterator`, but it did not yet provide
a public set value or set algebra.

The desired public abstraction needed to:

- avoid exposing an index's concrete storage type;
- preserve lazy execution and allow indexed results to borrow their backing
  sets without copying;
- support direct membership tests and reusable composition of query results;
- leave room for OR, NOT, predicates, and more targeted execution
  optimizations; and
- avoid materially slowing existing query, count, and sampling hot paths.

## Decision

Ixa introduced `EntitySet\<'a, E>` as an opaque public set-expression type. Its
internal expression tree could contain source leaves and union, intersection,
and difference nodes. Construction applied simple algebraic reductions and
ordered operands using size and cost estimates; evaluation remained lazy.

`ContextEntitiesExt::query` returned an `EntitySet`. Callers could test
membership with `contains`, consume the set through `IntoIterator`, compose it
with other sets, or materialize entity IDs explicitly with `to_owned_vec`.
`with_query_results` passed an `EntitySet` to its callback instead of exposing
an `IndexSet`. The method was kept because it gave callers an explicit scope
for the lifetime of the result, during which the context could not be mutated.
Changing the callback's argument type was technically a breaking change, but
existing client code could remain largely unchanged in practice.

`EntitySetIterator` remained a distinct public streaming form.
`query_result_iterator` constructed it directly so common query and sampling
paths did not have to build an intermediate `EntitySet`. The iterator executed
the expression lazily and included specialized paths for source-only
intersections and other common cases.

The lowest-level `SourceSet` and `SourceSetIterator` types remained private.
They provided a uniform implementation boundary over population, index, and
property-derived sources without making those representations part of the
public API.

At adoption, an `EntitySet` could borrow an index set through the context.
Consequently its lifetime was tied to an immutable context borrow, so the
context could not be mutated while the set or its iterator remained live.
Set-algebra operations and iteration consumed the set, and neither
`EntitySet` nor `EntitySetIterator` was cloneable. An index-backed source held
a `Ref\<IndexSet\<_>>` borrow guard from a `RefCell`, which could be neither
copied nor cloned, and once the set was returned the `RefCell` was no longer
available to produce another reference. Lifting this limit would have required
either a major rearchitecture or `unsafe`. Callers that needed owned results
across later context mutation could collect the entity IDs.

## Rationale

A public set abstraction expressed the semantics of a query result more
directly than an iterator alone. It allowed callers to combine independently
constructed results without forcing immediate execution, while keeping
membership tests and indexed traversal efficient. The type was also intended to
be more general than queries: a shared abstraction for sets of entities that
other subsystems could reuse instead of defining their own set wrappers.

Keeping representation and execution separate also created an optimization
boundary. Query construction could form and simplify a set expression, while
the iterator could select specialized execution strategies without changing
the query syntax or exposing index internals. More sophisticated expression
compilation, such as decision-diagram-based membership evaluation, remained a
possible later optimization rather than a requirement of the initial design.

The accompanying local benchmarks,
[posted on PR #786](https://github.com/CDCgov/ixa/pull/786#issuecomment-3931344892),
showed that this abstraction could be introduced without a broad performance
penalty. Of the 48 benchmarks compared, about half stayed within 2% of the
previous implementation, and the rest were split evenly between faster and
slower. The largest gains were about 36× for `with_query_results` over multiple
individually indexed properties and about 1.8× for whole-population sampling.
The regressions, mostly in counting, querying, and sampling, were about 3–9%;
the design therefore retained the direct iterator construction path and
explicit hot-path specializations.

## Consequences

- Query results became first-class set values with lazy union, intersection,
  and difference.
- Public APIs no longer needed to expose the concrete `IndexSet` container.
- Indexed queries could continue to borrow their backing sets rather than copy
  entity IDs, and unindexed or composed queries did not need eager
  materialization.
- Query meaning, result representation, and execution strategy had clearer
  boundaries for future extension and optimization.
- `EntitySet`'s borrow prevented context mutation while a borrowed result was
  live. Callers needing to mutate the context had to end that borrow or collect
  an owned vector.
- Consuming operations and the lack of cloning made repeated use less
  convenient at adoption; callers could rerun a cheap query or materialize its
  results. [ADR-0005](0005-maintain-property-indexes-eagerly.md) later removed
  the `RefCell` behind this limit, which made clone support possible.
- Lazy expression execution added internal complexity and required specialized
  paths to protect performance-sensitive iteration, counting, and sampling.

## Alternatives considered

### Keep iterator-only query results

The existing iterator API was efficient for one-pass consumers, but it did not
provide a reusable value for membership tests or set algebra. Building OR,
NOT, and combinations of separate query results would have required additional
query-specific machinery or eager collection.

### Continue exposing `IndexSet` through scoped callbacks

This preserved a fast path for a single indexed result, but coupled the public
API to one index container. It also forced unindexed queries to materialize a
set before invoking the callback and did not naturally represent composed
results.

### Return an owned collection

An owned vector or set would permit context mutation and repeated traversal,
but every query would pay allocation and materialization costs. It would
discard the ability to represent an indexed result as a borrowed view and
would make lazy composition impossible.

### Compile set expressions immediately

More sophisticated compilation of membership and iteration logic was
considered a possible future optimization. Requiring it initially would have
added substantial complexity before the public abstraction and its performance
characteristics were established. The adopted expression tree preserved that
option without depending on it.

## References

- [ADR-0001: Adopt a typed entity and property architecture](0001-adopt-typed-entity-property-architecture.md)
- [ADR-0005: Maintain property indexes eagerly without `RefCell`](0005-maintain-property-indexes-eagerly.md)
- [Issue #746: `EntitySet` and `EntitySetIterator`](https://github.com/CDCgov/ixa/issues/746)
- [PR #745: Rename `QueryResultIterator` to `EntitySetIterator`](https://github.com/CDCgov/ixa/pull/745)
- [PR #786: `EntitySet` and `EntitySetIterator`](https://github.com/CDCgov/ixa/pull/786)
