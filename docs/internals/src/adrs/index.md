# Architectural Decision Records

Architectural Decision Records (ADRs) explain why Ixa's architecture looks the
way it does. Each records a significant technical decision as it was understood
at the time: the problem, the constraints, the choice, and the alternatives.

ADRs are historical snapshots, not descriptions of the current code. When a
later decision replaces an earlier one, the earlier ADR's status says so and
links to its replacement.

ADRs whose titles begin with "Research:" record investigations and design
explorations rather than decisions.

The first ADRs were written after the decisions they record, so some of their
dates are approximate.

| Date | Record | Status |
| --- | --- | --- |
| 2026-02-09 | [ADR-0001: Adopt a typed entity and property architecture](0001-adopt-typed-entity-property-architecture.md) | Accepted |
| 2026-02 (approximate) | [ADR-0002: Research: Architectures for multiple kinds of property index](0002-research-property-index-architectures.md) | Research |
| 2026-02-27 | [ADR-0003: Represent query results with `EntitySet`](0003-represent-query-results-with-entity-set.md) | Accepted |
| 2026-03-13 | [ADR-0004: Research: Three approaches to conditional plan execution](0004-research-conditional-plan-execution.md) | Research |
| 2026-03-17 | [ADR-0005: Maintain property indexes eagerly without `RefCell`](0005-maintain-property-indexes-eagerly.md) | Accepted |
| 2026-05-07 | [ADR-0006: Research: Bimodal `sample_entity_whole_population` benchmark times](0006-research-sample-entity-benchmark-bimodality.md) | Research |
| 2026-05-21 | [ADR-0007: Research: A `VecDeque` plan queue for nearly ordered scheduling](0007-research-vecdeque-plan-queue.md) | Research |
| 2026-06-15 | [ADR-0008: Give each property concrete index ownership](0008-give-properties-concrete-index-ownership.md) | Accepted |
| 2026-06-15 | [ADR-0009: Key indexes by concrete property values](0009-key-indexes-by-concrete-property-values.md) | Accepted |
| 2026-06-15 | [ADR-0010: Restrict `Eq + Hash` to indexable properties](0010-restrict-eq-hash-to-indexable-properties.md) | Accepted |
| 2026-06-26 | [ADR-0011: Introduce composable triggers](0011-introduce-composable-triggers.md) | Accepted |
| 2026-07-07 | [ADR-0012: Define shutdown and shutdown-time plan semantics](0012-define-shutdown-semantics.md) | Accepted |
| 2026-07-10 | [ADR-0013: Distinguish passive plans from liveness-sustaining plans](0013-distinguish-passive-plans.md) | Accepted |
| 2026-07-27 | [ADR-0014: Replace index watermarks with eager new-entity dispatch](0014-replace-index-watermarks-with-eager-dispatch.md) | Accepted |
