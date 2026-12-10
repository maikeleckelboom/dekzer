# Dekzer engineering

How Dekzer's code is organized, how it evolves, and which guarantees it
keeps. These documents are the engineering specification;
[`AGENTS.md`](../../AGENTS.md) remains authoritative for project rules.
They describe the implemented state. Where they and the source disagree,
verify the source and correct the document. The December 2026 research
behind them is kept outside the repository as reference material, neither a
second specification nor a backlog.

## Documents

| Document | Contents |
| --- | --- |
| [Existing mechanisms](mechanisms.md) | What Dekzer already guarantees, where, and which tests prove it. Read before writing asynchronous, persistent or playback code. |
| [Glossary](../glossary.md) | The domain vocabulary: what each term means and where its boundary lies. |
| [Codebase structure](codebase-structure.md) | Crates, modules, dependency direction and naming. |
| [Coding conventions](coding-conventions.md) | How a feature is built inside: state, requests, events, rendering, resources, errors and real-time audio. |
| [Catalog relationships](catalog.md) | Artist identities and source credits, playable Tracks, release ownership and library upgrades. |
| [Persistence](persistence.md) | Data classes, stores, the clean baseline, migrations and backups. |
| [Roadmap](roadmap.md) | The five missions and their order, extension points, on-demand improvements and rejected proposals. |

## Status labels

| Label | Meaning |
| --- | --- |
| **Exists** | Implemented. Preserve it and reuse it. |
| **Accepted** | An agreed principle or decision. Binding for new work. |
| **Planned** | Foundation work scheduled in a [roadmap mission](roadmap.md#missions). |
| **Extension point** | A seam the design leaves open. No work now; do not close it. |
| **On demand** | An improvement adopted only when its trigger or a measurement shows the need. |
| **Rejected** | Would duplicate or weaken an existing mechanism. |

## Principles

**Accepted.** Practical rules, each enforced or checked somewhere.

1. **Crates separate constraint regimes. Modules are features. Files are
   responsibilities.** A crate is earned by a different constraint (no
   GPUI, real-time, storage, release cadence), never by size.
2. **Each piece of state has one owner, and each datum one writing
   module.** Others hold an identity, a handle or a snapshot.
3. **State flows down, facts flow up as events, intents travel to the
   owner.** Events carry identities; subscribers read current state, so
   duplicated or reordered events are harmless.
4. **A generation proves a request is current. A key proves its result
   still applies.** Use both: navigating A, B, A must not let a late first
   A publish.
5. **The interface shows confirmed state.** Persistent edits commit first;
   undo replays captured rows with compare-and-set.
6. **A guarantee is checked where it is committed**: inside the
   transaction, under the lease, or at publication. A type can help call
   order; it cannot keep a fact true.
7. **Commands are ordered.** Only adjacent commands of the same kind
   coalesce. Continuous gestures and positions travel out of band.
8. **Everything is bounded, and a refusal is visible to the listener.**
9. **Residency follows demand and belongs to whoever presents it.**
10. **Persisted data evolves by class.** Before public distribution, consolidate durable schemas into their owning baseline, refuse incompatible stores and reset development profiles. Freeze baselines and use immutable forward migrations when distribution establishes the compatibility commitment. Re-key incompatible products and caches.
11. **Standardize invariants, not mechanisms.** A pattern that fits one
    subsystem is not a convention for all.
12. **Claim only what you enforce.** Each guarantee names the compiler rule,
    runtime check or test that provides it.

## Reading order

Read the principles, then [existing mechanisms](mechanisms.md), then the
[coding conventions](coding-conventions.md). Structural or persistence work
starts with its own document and the [roadmap](roadmap.md).
