# Reddington roadmap

0. Evidence-based audit and licensing gate.
1. Architecture and typed workflow specification.
2. Rust runtime and durable execution.
3. Browser visual editor (React/TypeScript).
4. Persistent agents, memory and context.
5. Hermes adapter, tools, MCP, skills and plugins.
6. Multi-agent goals, routines, Kanban and gateway.
7. Security, recovery, observability and benchmarks.
8. Distributed execution and experimental reasoning engines.

Each phase requires acceptance tests and review. Proposed stack: Rust/Axum/Tokio, React, SQLite initially; all choices subject to ADRs. No implementation is claimed yet.

## Phase 0 checkpoint

The active draft PR includes pinned reference inventories, acceptance cases, the
official branding asset and a small RADES ledger. Targeted upstream tests and publicly documented editions are recorded.
Integrated behavior, commercial entitlement checks and human legal decisions remain open.

- Continue from the [Phase 0 state](docs/rades/phase-0-state.json) and [continuity policy](docs/rades/continuity-policy.md).
- Establish a reproducible behavior harness for the pinned reference versions and
  complete edition availability checks before final audit review.
- Prepare Phase 1 through the proposed [architecture](docs/architecture/README.md)
  and [validation plan](docs/architecture/validation.md). Begin product implementation
  after explicit human approval of the gate.

The Continuity 002 checkpoint adds measured Canvas and queue behavior and an
[optional-broker architecture comparison](docs/decisions/0003-execution-queue-comparison.md).
Worker crash and replay evidence inform the next durable execution contract.

## Continuities 003 and 004

The Phase 0 readiness opinion defines a bounded, independently authored local
core. The owner's Apache-2.0 decision and conditional implementation approval
are recorded in PR #1. Product work starts after exact-head validation of the
Phase 0 checkpoint. [Readiness](audit/continuity-003.md) and
[implementation backlog](docs/phase-1/backlog.md).

The first Phase 1 local increment now runs authored workflows from the browser
through the Rust/SQLite engine. It also exposes the deterministic agent,
profile memory, core tools and an optional ACP handshake to Hermes. The next
operational increment covers stronger isolation, external effects and
multi-host execution. [Implementation record](docs/phase-1/implementation.md)
