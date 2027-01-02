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

Each phase requires acceptance tests and review. The local product uses Rust, Axum, Tokio and SQLite with an independent browser editor. ADRs record the current stack and deferred alternatives.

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


## Continuity 005

The local effect broker exercises approval, lease fencing, bounded retries,
idempotent delivery to a controlled receiver and separately approved
compensation. The ACP supervisor negotiates sessions in an isolated process.
The Studio exposes the local provider, memory recalls, pure tools and JSON
ports. [Operational evidence and next actions](docs/phase-1/continuity-005.md)

1. Route one offline model through an authorized transport and verify its stream,
   cancel, real usage if present, and approved tool calls.
2. Add operator identity and authorization before exposing memory, audit,
   effects or model routes to multiple operators. Bound aggregate peer resources.
3. Extend workflow IR and editor with approval and tool nodes, then evaluate
   MCP manifests and scoped skills.
4. Measure graph rendering and recovery under controlled interruption, then
   use the evidence to scope distributed deployment.

[Resumable RADES checkpoint](docs/rades/continuity-005-state.json)

## Continuity 006

The Studio streams real local inference through an optional llama.cpp bridge.
Browser tests verify cancellation, a later prompt, provider usage and operator
approval for a scoped local reservation. The RADES handoff validates the plan,
the owner's GitHub directive, the exact reviewed SHA and its CI before
claiming the next task on a registered runner. [Evidence and acceptance](docs/phase-1/continuity-006.md)

The next task establishes a durable operator identity and access checks for
profile memory, runs and audit. Model-generated tool proposals, shared memory
and distributed runner activation follow the identity boundary and their
respective acceptance tests. [Checkpoint](docs/rades/continuity-006-state.json)

## F1-IDENTITY

Local Studio authentication is available through a private identity
configuration. Profile sessions are scoped to their own memory and turns.
Operators control workflow execution and effects, with audit attribution
and revocation of live run streams. The next task validates discovery
over a controlled local MCP transport. [Identity](docs/phase-1/identity.md) ·
[Checkpoint](docs/rades/identity-state.json)

## F1-TOOL-MCP

The local discovery CLI negotiates MCP 2025-11-25 in a sandboxed process.
It verifies explicitly permitted tool names and schema hashes before emitting
a catalog. The next lot exposes the verified catalog to authenticated Studio
operators. Tool execution remains a separate milestone.
[Discovery evidence and limits](docs/phase-1/mcp-discovery.md) ·
[Checkpoint](docs/rades/mcp-state.json)

## F1-MCP-CATALOG

An authenticated operator can inspect an MCP discovery snapshot in the
Studio and API. Startup verifies its pinned SHA-256 and validates its data,
and the server keeps the reviewed snapshot in memory. The next task validates
an explicitly selected pure call in a controlled local fixture.
[Catalog contract and reproduction](docs/phase-1/mcp-catalog.md) ·
[Checkpoint](docs/rades/mcp-catalog-state.json)

## F1-MCP-PURE-CALL

The local CLI invokes a single bundled MCP fixture after explicit operator
selection. Discovery and invocation share one deadline, and the client
checks the pinned input and output schemas. The next lot binds operator
approval to the tool schema and arguments with a limited-use receipt.
[Call contract and evidence](docs/phase-1/mcp-pure-call.md) ·
[Checkpoint](docs/rades/mcp-pure-state.json)

## F1-MCP-PURE-APPROVAL

A local authenticated operator can approve the bundled MCP preview fixture
and consume its session-scoped receipt once. The receipt binds the reviewed
schema and arguments, and SQLite commits its consumption before dispatch.
The next lot exposes explicit review and approval in the Studio.
[Approval contract and checks](docs/phase-1/mcp-pure-approval.md) ·
[Checkpoint](docs/rades/mcp-pure-approval-state.json)

## F1-STUDIO-MCP-PURE

Studio operators can review a fixed argument snapshot, approve its one-use
receipt and explicitly run the bundled pure fixture. The panel tracks
expiration, result and receipt status. The next lot specifies MCP approval
bound to a versioned workflow and a controlled pure node.
[Studio review and checks](docs/phase-1/studio-mcp-pure.md) ·
[Checkpoint](docs/rades/studio-mcp-pure-state.json)

## F1-MCP-WORKFLOW-SPEC

The v2 contract binds review to a workflow revision, run, node, fixture
bundle, schema and literal arguments. Consumption and the execution lease
share one transaction. A crash after reservation leaves a terminal unknown
outcome without automatic re-dispatch. The reference model exercises these
rules. The next lot implements and tests the SQLite store contract before
wiring a workflow node to a peer.
[Contract and cases](docs/phase-1/mcp-workflow-spec.md) ·
[Checkpoint](docs/rades/mcp-workflow-spec-state.json)

## F1-MCP-WORKFLOW-STORE

The SQLite v7 store pins approval to the run revision and operator login,
then consumes the receipt and reserves the specialized step in one commit.
Concurrent connections, deadline recovery, output fencing and replay are
covered by store acceptance tests. The next lot connects the pinned local
fixture to an authenticated supervisor with revocation and cancellation.
[Store and acceptance evidence](docs/phase-1/mcp-workflow-store.md) ·
[Checkpoint](docs/rades/mcp-workflow-store-state.json)

## F1-MCP-WORKFLOW-DISPATCH

An authenticated local supervisor can dispatch the packaged pure MCP
workflow fixture with a live operator receipt. Successful Bubblewrap
execution and sandbox denial have local HTTP evidence. The next lot
adds the v2 review and dispatch flow in the Studio.
[Runtime and acceptance evidence](docs/phase-1/mcp-workflow-dispatch.md) ·
[Checkpoint](docs/rades/mcp-workflow-dispatch-state.json)

## F1-STUDIO-MCP-WORKFLOW

Studio operators can author the fixed MCP preview node, review the run's
pinned inputs and separately approve and dispatch it. Chromium desktop
and smartphone acceptance covers keyboard interaction, stale approval
and replay. A real sandbox cancellation check observes the slow peer
and verifies that its slot becomes available. The next lot specifies
versioned local skills and profile access.
[Studio and cancellation evidence](docs/phase-1/studio-mcp-workflow.md) ·
[Checkpoint](docs/rades/studio-mcp-workflow-state.json)

## F1-SKILLS-CONTRACT

The local skill contract defines a strict manifest and SKILL.md text,
immutable revisions, operator publication, and profile grants fenced
by generation. The executable model verifies provenance, cross-profile
denials, revocation and the boundary between skill content and tool
authorization. The next lot implements the SQLite registry and verifies
concurrent publication and revocation.
[Contract and tests](docs/phase-1/skills-contract.md) ·
[Checkpoint](docs/rades/skills-contract-state.json)

## F1-SKILLS-STORE

The SQLite v8 registry stores reviewed revisions, profile grants and
audit events. Independent connections and a restored snapshot verify
concurrent publication, durable revocation and stale admission denial.
The next lot connects these operations to authenticated HTTP routes
and checks profile access and session revocation.
[SQLite registry and tests](docs/phase-1/skills-store.md) ·
[Checkpoint](docs/rades/skills-store-state.json)

## F1-SKILLS-API

Authenticated local operators can draft, review, publish and grant
versioned skills through HTTP. Profile-specific catalog and read
routes verify the live session and exact grant generation. The next
lot admits one explicitly selected skill to a deterministic agent turn.
[Routes and acceptance evidence](docs/phase-1/skills-api.md) ·
[Checkpoint](docs/rades/skills-api-state.json)

## F1-SKILLS-TURN-CONTEXT

An authenticated profile can attach one explicitly selected skill to a
deterministic local turn. Admission checks the current grant generation
inside the turn transaction. The receipt retains the skill reference,
and old records keep their canonical replay behavior. The next lot
adds selection and receipt inspection in Studio.
[Turn context and evidence](docs/phase-1/skills-turn-context.md) ·
[Checkpoint](docs/rades/skills-turn-context-state.json)

## F1-STUDIO-SKILL-TURN

An authenticated profile can review granted skill revisions as literal
text, select one by keyboard and inspect its provenance in a deterministic
turn receipt. Desktop and smartphone tests exercise revocation and a
fresh selection. The next lot connects operator publication and grants
to the Studio.
[Studio and acceptance evidence](docs/phase-1/studio-skill-turn.md) ·
[Checkpoint](docs/rades/studio-skill-turn-state.json)

## F1-STUDIO-SKILL-ADMIN

A Studio operator can create, inspect and publish a local skill revision,
then grant or revoke profile access after inspecting the current
generation. Chromium exercises two independent operators and a profile
through the publication, grant, turn and revocation flow. The next lot
adds a paginated operator catalog for discovering persisted revisions.
[Studio administration evidence](docs/phase-1/studio-skill-admin.md) ·
[Checkpoint](docs/rades/studio-skill-admin-state.json)

## F1-SKILLS-ADMIN-CATALOG

An authenticated operator can discover persisted drafts and published
revisions through a paginated Studio catalog. The detail view fetches
the exact package reference on demand. The next lot specifies a scoped
profile turn backed by local inference.
[Catalog and acceptance evidence](docs/phase-1/skills-admin-catalog.md) ·
[Checkpoint](docs/rades/skills-admin-catalog-state.json)

## F1-PROFILE-INFERENCE-CONTRACT

The profile inference design separates scoped SQLite admission from
streaming model execution. The reference model checks live identity,
pinned context, idempotency and late completion fencing. Runtime work
starts with the SQLite store, followed by the authenticated bridge,
Studio integration and real-model acceptance.
[Contract and acceptance plan](docs/phase-1/profile-inference-contract.md) ·
[Decision](docs/decisions/0008-profile-inference.md) ·
[Checkpoint](docs/rades/profile-inference-contract-state.json)

## F1-PROFILE-INFERENCE-STORE

SQLite v9 stores a scoped model-turn receipt, its attempt state and
confirmed output. Independent connections verify duplicate admission,
grant generation, session fencing and recovery from a restored backup.
The next lot connects the store to authenticated streaming.
[Store and acceptance evidence](docs/phase-1/profile-inference-store.md) ·
[Checkpoint](docs/rades/profile-inference-store-state.json)

## F1-PROFILE-INFERENCE-BRIDGE

The guarded model route streams scoped local text and records the final
receipt in SQLite. The loopback test runs the bundled bridge against
a simulated SSE peer and verifies cancellation, logout and restart
recovery. The next lot connects the Studio and validates a real model
with an authenticated profile.
[Bridge and acceptance evidence](docs/phase-1/profile-inference-bridge.md) ·
[Checkpoint](docs/rades/profile-inference-bridge-state.json)

## F1-STUDIO-PROFILE-INFERENCE

An enabled profile can stream a real local GGUF in Studio, cancel a
prompt, and retrieve a confirmed result by request key after signing in
again. The desktop and mobile Chromium cases cover scope isolation and
recovery of the model slot after cancellation. The next lot measures the
effective context boundary before enabling text attachments.
[Studio and real-model evidence](docs/phase-1/studio-profile-inference.md) ·
[Checkpoint](docs/rades/studio-profile-inference-state.json)

## F1-LOCAL-MODEL-CONTEXT-PROBE

The pinned llama.cpp build reported a 768-token context per slot.
Template-aware accounting and controlled output found a 672-token
input boundary for a 96-token reserve. The probe distinguishes HTTP
refusal, shortened output and context shifts. The next lot implements
preflight on the verified route before opening generation.
[Probe and reproduction](docs/phase-1/local-model-context-probe.md) ·
[Checkpoint](docs/rades/local-model-context-probe-state.json)

## F1-LOCAL-MODEL-CONTEXT-GUARD

An operator-enabled preflight validates the pinned peer and counts the
rendered message on the completion connection before dispatch. The
real profile route admitted 672 tokens and refused 673 with the same
96-token reserve. The next lot applies the guard to authorized memory
and skill context.
[Guard and reproduction](docs/phase-1/local-model-context-guard.md) ·
[Checkpoint](docs/rades/local-model-context-guard-state.json)

## F1-PROFILE-INFERENCE-CONTEXT-ATTACHMENTS

The verified local route admits a profile's memory note and a pinned
skill revision into the bounded model message. Synthetic peer tests
cover revocation, isolation, reserved tokens, budget errors and a
blocked tool delta. A real GGUF turn used both attachments after a new
login. The next lot integrates selection and receipts in Studio.
[Attachment and real-model evidence](docs/phase-1/profile-inference-context-attachments.md) ·
[Checkpoint](docs/rades/profile-inference-context-attachments-state.json)

## F1-STUDIO-PROFILE-CONTEXT

Studio profiles on a verified local route can select a memory note,
review a skill revision and recover its provenance after signing in
again. Real-model browser tests cover stale grants and budget rejection.
The next lot returns to the Hermes ACP path to verify a local model
turn with explicit text-only authority.
[Studio evidence](docs/phase-1/studio-profile-context.md) ·
[Checkpoint](docs/rades/studio-profile-context-state.json)

## F1-ACP-LOCAL-TEXT-PROBE

Hermes ACP v1 completed a streamed text turn and acknowledged cancellation
against the pinned llama.cpp model in a private namespace. The small window
required the explicit local `lmstudio` adapter context configuration.
Both generation requests carried zero tool schemas. The next increment
specifies a governed local route and separates completed-turn usage from
unverified counters on cancellation.
[Experiment](docs/phase-1/hermes-acp-local-text-probe.md) ·
[Checkpoint](docs/rades/hermes-acp-local-text-state.json)

## F1-ACP-LOCAL-BOUNDARY

The local text route contract defines an operator-pinned manifest, a
broker between the Hermes and model sockets, context admission, per-turn
usage and explicit cleanup before slot reuse. The serial contract tests
cover policy, counters and cancellation fencing. The pinned backend
reported its effective 4,096-token window through a Unix socket.
Broker fixtures are next, followed by capsule supervision on an executor
with delegated cgroups.
[Contract and acceptance](docs/phase-1/hermes-acp-local-boundary.md) ·
[Checkpoint](docs/rades/hermes-acp-local-boundary-state.json)

## F1-ACP-LOCAL-BROKER

The local broker handles one text generation over separate Unix
sockets. It verifies the pinned backend and complete context before
dispatch and publishes usage from a valid terminal stream. Fixtures
cover refusals and non-retryable failures. A pinned llama.cpp model
completed one turn through the broker. The next increment combines
the broker with the ACP capsule supervisor.
[Broker and evidence](docs/phase-1/hermes-acp-local-broker.md) ·
[Checkpoint](docs/rades/hermes-acp-local-broker-state.json)

## F1-ACP-LOCAL-SUPERVISOR-CORE

The supervisor now has a durable single-slot reservation, a guarded
cgroup launcher, cleanup fencing and a loopback relay to the broker.
Lifecycle fixtures and a real Hermes ACP transport probe validate the
separate layers. The read-only cgroup in the current executor blocks
qualification of aggregate limits. The next lot composes the operator
route before qualification on a compatible host.
[Supervisor core](docs/phase-1/hermes-acp-local-supervision-core.md) ·
[Checkpoint](docs/rades/hermes-acp-local-supervision-core-state.json)

## F1-ACP-LOCAL-OPERATOR

The opt-in CLI attaches the sealed inventory, isolated model and
Hermes capsules, and broker to the same reservation. The operator
composition completed a real text turn in a local fixture. The
production entrypoint refused the read-only cgroup executor.
Dedicated host qualification remains pending. The next independently
executable lot specifies profile memory retention.
[Operator route](docs/phase-1/hermes-acp-local-operator.md) ·
[Checkpoint](docs/rades/hermes-acp-local-operator-state.json)

## F1-MEMORY-RETENTION-CONTRACT

The profile-memory contract adds an optional absolute deadline, a
single visibility rule for direct reads and new turn admissions,
and bounded collection. It preserves historical receipts and avoids
copying new time-limited notes into deterministic receipts. A local
HTTP probe confirmed the existing delete and history behavior.
The next increment implements and verifies the SQLite migration.
[Contract and tests](docs/phase-1/profile-memory-retention.md) ·
[Checkpoint](docs/rades/profile-memory-retention-contract-state.json)

## F1-MEMORY-RETENTION-STORE

SQLite v10 applies note expiration to direct access and new turn
admissions. Bounded collection, renewal races and legacy migration
are covered by store tests. Timed deterministic receipts contain
provenance while earlier receipts retain their original shape. The
next lot exposes the policy through the authenticated memory API
and schedules collection.
[Store and evidence](docs/phase-1/profile-memory-retention-store.md) ·
[Checkpoint](docs/rades/profile-memory-retention-store-state.json)

## F1-MEMORY-RETENTION-API

The authenticated memory PUT accepts an absolute expiry or a
request to clear it. The HTTP process runs bounded startup and
periodic collection, including with external workflow workers.
Loopback tests cover scope, legacy input, expiry, historical
receipts and collection across restarts. The next lot integrates
retention controls in Studio.
[API and evidence](docs/phase-1/profile-memory-retention-api.md) ·
[Checkpoint](docs/rades/profile-memory-retention-api-state.json)

## F1-MEMORY-RETENTION-STUDIO

The Studio loads a profile note and lets the user set or remove an
absolute UTC expiry. The editor clears its draft when the profile or
key changes. A Chromium smoke test exercises the real API on desktop
and smartphone viewports. The next lot specifies scoped text search
over active notes.
[Studio and evidence](docs/phase-1/studio-memory-retention.md) ·
[Checkpoint](docs/rades/studio-memory-retention-state.json)

## F1-MEMORY-TEXT-SEARCH-CONTRACT

The proposed API defines literal search over active notes in one authorized
profile, with metadata results and bounded key-based pagination. A SQLite
reference verifies visibility, legacy notes and cursor behavior. Next comes
the Rust store, followed by the authenticated endpoint and Studio.
[Contract and evidence](docs/phase-1/profile-memory-text-search.md) ·
[Checkpoint](docs/rades/profile-memory-text-search-contract-state.json)

## F1-MEMORY-TEXT-SEARCH-STORE

The Rust store queries active SQLite notes by profile and returns only
metadata. Tests cover migration, restart, literal matching, exclusive key
cursors, and a read during an independent write. The next increment
applies session and scope checks at the HTTP boundary.
[Store and evidence](docs/phase-1/profile-memory-text-search-store.md) ·
[Checkpoint](docs/rades/profile-memory-text-search-store-state.json)

## F1-MEMORY-TEXT-SEARCH-API

The authenticated API searches active notes in an authorized profile. It
revalidates the session before querying SQLite, bounds the request body,
and returns metadata with an exclusive-key cursor. Loopback tests cover
isolation, session replacement, logout, legacy access and sanitized errors.
The next increment connects the endpoint to the Studio.
[API and evidence](docs/phase-1/profile-memory-text-search-api.md) ·
[Checkpoint](docs/rades/profile-memory-text-search-api-state.json)

## F1-MEMORY-TEXT-SEARCH-STUDIO

Studio searches active keys within the authenticated profile and displays
paginated metadata. The user opens a value by selecting its key. A change
of profile or search text discards requests and old results. The next lot
specifies explicit read grants for shared memory between profiles.
[Studio and evidence](docs/phase-1/studio-memory-text-search.md) ·
[Checkpoint](docs/rades/studio-memory-text-search-state.json)

## F1-MEMORY-SHARING-CONTRACT

The proposal grants a named profile member access to one current note
revision, with explicit scope and expiration. The reference tests establish
recipient isolation, revocation, private turn receipts, and backup restore
semantics. Next comes a SQLite store increment, followed by identity, API,
Studio, and local turn admission.
[Contract and evidence](docs/phase-1/profile-memory-sharing.md) ·
[Checkpoint](docs/rades/profile-memory-sharing-contract-state.json)

## F1-MEMORY-SHARING-STORE

SQLite v11 persists opaque note revisions and scoped, expiring grants.
Managed backup snapshots retain grant tombstones and omit active authority.
Rust integration tests cover migration, visibility, concurrent retries,
revocation, quotas, and recovery. The next increment connects grants to
live HTTP identity and membership checks.
[Store and evidence](docs/phase-1/profile-memory-sharing-store.md) ·
[Checkpoint](docs/rades/profile-memory-sharing-store-state.json)

## F1-MEMORY-SHARING-API

The authenticated API supports explicit issue, discovery, opening, and
revocation for members with a configured affiliation. SQLite v12 records
issue and revocation in the same transaction as the grant. Loopback tests
cover recipient isolation, a membership change across restart, concurrent
revocation, and sanitized audit. Next comes Studio review and selection.
[API and evidence](docs/phase-1/profile-memory-sharing-api.md) ·
[Checkpoint](docs/rades/profile-memory-sharing-api-state.json)

## F1-MEMORY-SHARING-STUDIO

An affiliated profile member can review a fixed note revision, issue or
revoke a grant, and browse sent grants and received notes. Studio reads
the value when the recipient selects a note. Browser checks cover keyboard
use on desktop and smartphone viewports. The next increment admits an
explicitly authorized reference to a local model turn.
[Studio and evidence](docs/phase-1/studio-memory-sharing.md) ·
[Checkpoint](docs/rades/studio-memory-sharing-state.json)

## F1-MEMORY-SHARING-LOCAL-TURN

A guarded local model can use an explicitly selected grant with turn
permission. The recipient's affiliation scopes idempotence and receipts.
The stream carries model text and the durable receipt carries provenance,
state, finish reason and available token counts. Studio selection follows
in the next increment.
[API and evidence](docs/phase-1/shared-memory-local-turns.md) ·
[Checkpoint](docs/rades/shared-memory-local-turn-state.json)

## F1-MEMORY-SHARING-TURN-STUDIO

An eligible received grant can be selected for one guarded local turn.
The Studio streams the model response and exposes a separate receipt type
for recipient-scoped provenance and usage. Browser checks cover revocation
and cancellation on desktop and smartphone viewports. The next increment
specifies local semantic search with profile scope and retention.
[Studio and evidence](docs/phase-1/studio-shared-memory-turns.md) ·
[Checkpoint](docs/rades/studio-shared-memory-turn-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-CONTRACT

The proposed private search uses a local embedding provider, exact cosine
ranking, and a derived SQLite index scoped by profile, note revision, and
model generation. The reference tests cover authorization and invalidation
and compare the literal query with synthetic vectors on a fixed corpus. The
next increment qualifies an actual local embedding provider with measured
relevance, execution cost, and isolation.
[Contract and evidence](docs/phase-1/profile-memory-semantic-search.md) ·
[ADR](docs/decisions/0012-profile-memory-semantic-search.md) ·
[Checkpoint](docs/rades/profile-memory-semantic-search-contract-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-PROVIDER-PROBE

Pinned Qwen embeddings ran locally with only loopback and ranked the
expected note first for both synthetic paraphrases. The report records
quality, wall time, CPU, RSS, token boundaries, cancellation and restart.
The next increment implements the derived SQLite index. A separate
supervisor integration precedes API exposure to profiles.
[Probe and evidence](docs/phase-1/profile-memory-embedding-probe.md) ·
[Checkpoint](docs/rades/profile-memory-embedding-probe-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-STORE

SQLite v14 reserves indexing work per private note revision and model
generation. The store fences stale leases, retries bounded failures, ranks
live vectors, and excludes derived data from managed backups. The next
increment supervises the local embedding process before API exposure.
[SQLite and evidence](docs/phase-1/profile-memory-semantic-store.md) ·
[Checkpoint](docs/rades/profile-memory-semantic-store-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-RUNTIME

The Linux embedding supervisor verifies fixed artifacts, seals its copy
of the weights, and admits tokens before inference in a private model
capsule. SQLite publishes vectors only for current note revisions. The
next increment adds the private authenticated search API, including a
live authorization check after inference.
[Supervisor and evidence](docs/phase-1/profile-memory-embedding-runtime.md) ·
[Checkpoint](docs/rades/profile-memory-embedding-runtime-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-API

Opted-in profiles can query the private SQLite semantic index through
the authenticated loopback API. The service rechecks live login and
generation, returns metadata, and indexes eligible private revisions
through the bounded local supervisor. The next increment adds the
explicit semantic search mode to Studio.
[API and evidence](docs/phase-1/profile-memory-semantic-api.md) ·
[Checkpoint](docs/rades/profile-memory-semantic-api-state.json)

## F1-MEMORY-SEMANTIC-SEARCH-STUDIO

Profile owners can choose semantic similarity in Studio. Literal text
remains the default and preserves pagination. Results load note values
only after selection, indicate partial coverage, and discard obsolete
responses when the search mode changes. The next increment specifies
supervised delegation within a profile.
[Studio and evidence](docs/phase-1/studio-memory-semantic-search.md) ·
[Checkpoint](docs/rades/studio-memory-semantic-search-state.json)

## F1-AGENT-DELEGATION-CONTRACT

The first supervised delegation is bound to the login that owns a
completed turn. A reviewed argument selects one versioned local pure
tool, with bounded attempts, cancellation, and a sanitized durable
receipt. The SQLite reference exercises authorization, competing
leases and recovery. The next increment implements the durable store.
[Contract and evidence](docs/phase-1/profile-agent-delegation-contract.md) ·
[ADR](docs/decisions/0013-profile-agent-delegation.md) ·
[Checkpoint](docs/rades/profile-agent-delegation-contract-state.json)

## F1-AGENT-DELEGATION-STORE

SQLite v15 persists approved pure tasks, binding reservations to the
original login and rejecting stale completions. It retains sanitized
receipts and events and removes delegation payloads from managed
backups. The next increment integrates authenticated dispatch and the
bounded pure tool executor.
[Store and evidence](docs/phase-1/profile-agent-delegation-store.md) ·
[Checkpoint](docs/rades/profile-agent-delegation-store-state.json)

## F1-AGENT-DELEGATION-DISPATCH

Authenticated profiles can approve one of the fixed local pure tools
against a completed turn from the same login. The dispatcher rechecks
session authority and the lease before committing a result. The
loopback smoke covers both tools, replay, access boundaries and events.
The next increment adds task review and tracking to Studio.
[API and evidence](docs/phase-1/profile-agent-delegation-dispatch.md) ·
[Checkpoint](docs/rades/profile-agent-delegation-dispatch-state.json)

## F1-AGENT-DELEGATION-STUDIO

After a completed private turn, enabled profiles can review the tool,
manifest and exact argument, then approve and track the task from Studio.
Switching turns or signing out clears results and aborts pending requests.
The next increment defines profile-scoped persistent goals and their state
transitions.
[Studio and evidence](docs/phase-1/studio-agent-delegation.md) ·
[Checkpoint](docs/rades/studio-agent-delegation-state.json)

## F1-PROFILE-GOALS-CONTRACT

The SQLite reference specifies profile-owned goals, revision-checked
commands and an atomic audit event for every successful change.
Two writers competing on the same revision produce one committed
transition. Reopening the store after an injected audit failure exposes
the last committed state. The next increment implements the Rust store.
[Contract and evidence](docs/phase-1/profile-goals-contract.md) ·
[Checkpoint](docs/rades/profile-goals-contract-state.json)

## F1-PROFILE-GOALS-STORE

SQLite v16 stores profile goals and revisioned events in the same
transaction. Migration, competing writers, pagination, rollback and
managed backup recovery are covered by Rust tests. The RADES handoff
now persists CI wait and claim ownership across invocations. The next
increment adds the authenticated HTTP API.
[Store](docs/phase-1/profile-goals-store.md) ·
[CI continuity](docs/rades/ci-continuity.md) ·
[Checkpoint](docs/rades/profile-goals-store-state.json)

## F1-PROFILE-GOALS-API

Authenticated profile members can create, review and transition goals
via HTTP. The test covers revision conflicts, session replacement,
sanitized history and recovery after the HTTP process stops. The next
increment adds the Studio controls and keyboard acceptance tests.
[API and evidence](docs/phase-1/profile-goals-api.md) ·
[Checkpoint](docs/rades/profile-goals-api-state.json)

## F1-PROFILE-GOALS-STUDIO

Profile members can create, revise, pause, complete and cancel goals in
Studio. The panel pages the history, reloads a conflicting revision and
discards delayed results at sign-out. Chromium verifies keyboard use
on desktop and smartphone viewports. The next increment defines
profile-scoped Kanban boards and dependency validation.
[Studio and evidence](docs/phase-1/studio-profile-goals.md) ·
[Checkpoint](docs/rades/studio-profile-goals-state.json)

## F1-PROFILE-KANBAN-CONTRACT

The executable SQLite reference defines profile-owned boards, a shared
optimistic revision and manual card transitions. It verifies dependency
cycles, prerequisites, competing writers and rollback when an audit
event fails. The next increment implements the Rust store.
[Contract and evidence](docs/phase-1/profile-kanban-contract.md) ·
[Checkpoint](docs/rades/profile-kanban-contract-state.json)

## F1-PROFILE-KANBAN-STORE

SQLite v17 stores boards, cards, dependency edges and revisioned events.
Tests cover migration from v16, cycle prevention under concurrent
writes, bounded snapshots, rollback and managed backup recovery.
The next increment adds the authenticated HTTP surface.
[Store and evidence](docs/phase-1/profile-kanban-store.md) ·
[Checkpoint](docs/rades/profile-kanban-store-state.json)

## F1-PROFILE-KANBAN-API

Authenticated profile members can create boards, review bounded
snapshots and apply versioned card commands through HTTP. Loopback
tests cover competing revisions, cycles, prerequisites, session
revocation and restart. The next increment adds the Kanban Studio.
[API and evidence](docs/phase-1/profile-kanban-api.md) ·
[Checkpoint](docs/rades/profile-kanban-api-state.json)

## F1-PROFILE-KANBAN-STUDIO

Studio presents private boards with four columns, explicit prerequisites,
revision-aware actions and paginated history. Browser acceptance covers
keyboard use in desktop and smartphone viewports, conflict recovery,
cycle rejection and delayed responses at sign-out. The next increment
defines profile-owned routines and missed-occurrence policy.
[Studio and evidence](docs/phase-1/studio-profile-kanban.md) ·
[Checkpoint](docs/rades/studio-profile-kanban-state.json)

## F1-PROFILE-ROUTINES-CONTRACT

The SQLite reference specifies profile-owned UTC schedules, manual
enable and pause, bounded missed-occurrence policies and transactional
deduplication. Tests exercise elapsed windows, clock boundaries,
concurrent planners and recovery after an audit failure. The next
increment implements and migrates the Rust store.
[Contract and evidence](docs/phase-1/profile-routines-contract.md) ·
[Checkpoint](docs/rades/profile-routines-contract-state.json)

## F1-PROFILE-ROUTINES-STORE

SQLite v18 persists profile schedules, revisioned configuration, due
decisions and inert occurrences. Rust integration tests cover migration
from v17, authorization, bounded history, audit rollback, concurrent
writers and managed backup recovery. The next increment exposes the
authenticated configuration and history through HTTP.
[Store and evidence](docs/phase-1/profile-routines-store.md) ·
[Checkpoint](docs/rades/profile-routines-store-state.json)

## F1-PROFILE-ROUTINES-API

Authenticated profile members can create, replace, enable and pause
schedules through HTTP, and inspect three independently paged history
collections. Loopback tests cover session scope, revision conflicts,
revocation and restart. The next increment connects the inert planner
to a local supervisor with explicit profile scope.
[API and evidence](docs/phase-1/profile-routines-api.md) ·
[Checkpoint](docs/rades/profile-routines-api-state.json)

## F1-PROFILE-ROUTINES-SUPERVISOR

The local HTTP process can plan inert occurrences for an explicit list
of authenticated profiles. Read-only idle checks, bounded batches and
progressive error backoff keep each pass controlled. Process acceptance
covers opt-in, profile scope and restart without duplicate receipts.
The next increment adds routine configuration and history to Studio.
[Supervisor and evidence](docs/phase-1/profile-routines-supervisor.md) ·
[Checkpoint](docs/rades/profile-routines-supervisor-state.json)

## F1-PROFILE-ROUTINES-STUDIO

Studio exposes UTC schedules, missed-time policies, revision-aware
controls and independently paged configuration, decision and occurrence
history. Chromium acceptance exercises keyboard focus and profile
isolation in desktop and smartphone viewports. The next increment
specifies authorization and durable identity for conditional local
delivery in an independent model.
[Studio and evidence](docs/phase-1/studio-profile-routines.md) ·
[Checkpoint](docs/rades/studio-profile-routines-state.json)

## F1-PROFILE-ROUTINES-DELIVERY-CONTRACT

The SQLite reference specifies optional same-profile inbox delivery.
It pins authorization to a generation, applies an explicit occurrence
condition, and verifies revocation, competing consumers and atomic
publication. Existing occurrences remain inert. The next increment
implements the Rust store and migration without backfilling delivery.
[Contract and evidence](docs/phase-1/profile-routines-delivery-contract.md) ·
[Checkpoint](docs/rades/profile-routines-delivery-contract-state.json)

## F1-PROFILE-ROUTINES-DELIVERY-STORE

SQLite v19 adds generation-bound delivery grants, transactional capture
and a same-profile inbox. Existing occurrences are preserved without
backfill. Managed backups keep inbox history and close delivery grants
in the copy. The next increment connects the bounded consumer to the
local supervisor.
[Store and evidence](docs/phase-1/profile-routines-delivery-store.md) ·
[Checkpoint](docs/rades/profile-routines-delivery-store-state.json)

## F1-PROFILE-ROUTINES-DELIVERY-RUNTIME

The local supervisor now plans and consumes separate bounded batches for
each configured profile. The process test demonstrates rollback, restart,
revocation, profile isolation and same-profile inbox delivery. The next
increment exposes grants and inbox history to authenticated profile members.
[Runtime and evidence](docs/phase-1/profile-routines-delivery-runtime.md) ·
[Checkpoint](docs/rades/profile-routines-delivery-runtime-state.json)

## F1-PROFILE-ROUTINES-DELIVERY-API

The authenticated API exposes generation-checked grants and the local
inbox to members of the owning profile. Loopback acceptance covers real
publication and readback, competing grants, revocation and fixed pagination.
The next increment adds grant review and inbox history to Studio.
[API and evidence](docs/phase-1/profile-routines-delivery-api.md) ·
[Checkpoint](docs/rades/profile-routines-delivery-api-state.json)

## F1-PROFILE-ROUTINES-DELIVERY-STUDIO

Studio displays the fixed local destination and selected policy before
authorization, handles generation conflicts and exposes the paged profile
inbox. Chromium acceptance covers keyboard and session isolation in desktop
and smartphone viewports. The next increment specifies durable scheduling
for pure local workflows with revision binding and idempotent admission.
[Studio and evidence](docs/phase-1/studio-profile-routine-delivery.md) ·
[Checkpoint](docs/rades/studio-profile-routine-delivery-state.json)

## F1-WORKFLOW-SCHEDULE-CONTRACT

The SQLite reference specifies revision-pinned admission of pure local
workflows from UTC schedules. It exercises operator scope, occurrence
identity, shared queue capacity, revocation, rollback and managed
restoration. The next increment implements the Rust store and migration.
[Contract and evidence](docs/phase-1/workflow-schedule-contract.md) ·
[Checkpoint](docs/rades/workflow-schedule-contract-state.json)

## F1-WORKFLOW-SCHEDULE-STORE

SQLite v20 persists UTC schedules and revision-pinned admissions.
Scheduled and manual work share the local queue and its capacity.
Tests cover v19 migration, native worker execution, rollback, contention
and managed backup. The next increment connects this store to the
explicitly enabled local scheduler.
[Store and evidence](docs/phase-1/workflow-schedule-store.md) ·
[Checkpoint](docs/rades/workflow-schedule-store-state.json)

## F1-WORKFLOW-SCHEDULE-RUNTIME

The authenticated HTTP server can opt in to supervising due UTC schedules.
Process acceptance exercises shared queue capacity, transactional rollback,
restart, and revision-pinned execution by an independent worker. The next
increment exposes authenticated schedule management and history.
[Runtime and evidence](docs/phase-1/workflow-schedule-runtime.md) ·
[Checkpoint](docs/rades/workflow-schedule-runtime-state.json)

## F1-WORKFLOW-SCHEDULE-API

Authenticated operators can create, list, change and pause local schedules,
inspect paged decisions, and revoke scheduled admission for a specific
publication. Loopback acceptance exercises competing revisions, pause,
revocation, pinned execution and history after restart. The next increment
adds the workflow schedule controls and decision history to Studio.
[API and evidence](docs/phase-1/workflow-schedule-api.md) ·
[Checkpoint](docs/rades/workflow-schedule-api-state.json)

## F1-WORKFLOW-SCHEDULE-STUDIO

Studio gives authenticated operators access to UTC schedule configuration,
explicit review of pinned publications, and paged decision history.
Chromium acceptance covers keyboard navigation, mobile layout, concurrent
changes, and late responses after sign-out. The next increment specifies
local authenticated webhook admission for pure workflow publications.
[Studio and evidence](docs/phase-1/studio-workflow-schedules.md) ·
[Checkpoint](docs/rades/studio-workflow-schedules-state.json)

## F1-WORKFLOW-WEBHOOK-CONTRACT

The local webhook contract pins a pure workflow publication to a dedicated
rotatable credential and a durable receipt. The SQLite reference covers
bounded input, queue backpressure, admission across restarts, revocation
races and sanitized audit. The next increment adds the Rust store and
transactional integration with the existing queue.
[Contract and evidence](docs/phase-1/workflow-webhook-contract.md) ·
[Checkpoint](docs/rades/workflow-webhook-contract-state.json)

## F1-WORKFLOW-WEBHOOK-STORE

SQLite v21 persists webhook registrations and receipts. Admission revalidates
authority and shares the existing queue and pure worker. A managed backup
retains receipts and removes credential verifiers from the copy. The next
increment connects the store to an explicitly enabled loopback HTTP listener.
[Store and evidence](docs/phase-1/workflow-webhook-store.md) ·
[Checkpoint](docs/rades/workflow-webhook-store-state.json)

## F1-WORKFLOW-WEBHOOK-HTTP

An opt-in loopback endpoint accepts JSON events for a pinned pure workflow.
Operator-only provisioning issues rotatable credentials and the receipt
survives server restart. Loopback acceptance covers body limits, real
read timeout, admission backpressure and revocation in flight. The next
increment adds authenticated webhook management to Studio.
[HTTP and evidence](docs/phase-1/workflow-webhook-http.md) ·
[Checkpoint](docs/rades/workflow-webhook-http-state.json)

## F1-WORKFLOW-WEBHOOK-STUDIO

Studio gives operators a paged webhook catalog, pinned publication
review, and one-time credential display. Chromium acceptance covers
keyboard navigation, mobile layout, concurrent generation changes,
and credential cleanup. The next increment specifies deterministic
conditions and branching for pure workflows.
[Studio and evidence](docs/phase-1/studio-workflow-webhooks.md) ·
[Checkpoint](docs/rades/studio-workflow-webhooks-state.json)

## F1-WORKFLOW-CONDITIONS-CONTRACT

The proposed IR v3 adds typed binary conditions, explicit source ports,
and durable decisions for pure workflows. The SQLite reference covers
branch fan-out, skipped subtrees, rollback, lease recovery, revision-pinned
replay, and existing IR v1 workflows. The next increment implements and
validates this contract in the Rust runtime.
[Contract and evidence](docs/phase-1/workflow-conditions-contract.md) ·
[Checkpoint](docs/rades/workflow-conditions-contract-state.json)

## F1-WORKFLOW-CONDITIONS-ENGINE

The Rust runtime admits pure IR v3 workflows manually and persists branch
choices, skipped subtrees and leaf results in SQLite v22. Exact JSON type
checks run through HTTP, storage, a worker and replay. The next increment
adds conditional graph editing and number-preserving inputs to Studio.
[Engine and evidence](docs/phase-1/workflow-conditions-engine.md) ·
[Checkpoint](docs/rades/workflow-conditions-engine-state.json)

## F1-WORKFLOW-CONDITIONS-STUDIO

Studio creates and edits pure conditions with explicit branch ports and
typed predicates. Manual submission preserves numeric tokens and execution
history exposes the chosen port and skipped steps. Chromium acceptance
covers desktop, smartphone and replay of a distinct pinned revision.
The next increment specifies durable timed waits for pure workflows.
[Studio and evidence](docs/phase-1/studio-workflow-conditions.md) ·
[Checkpoint](docs/rades/studio-workflow-conditions-state.json)

## F1-WORKFLOW-WAIT-CONTRACT

The proposed IR v4 adds a bounded timed wait to pure workflows. The
SQLite reference persists the UTC deadline, releases the lease, and
checks bounded wakeup, cancel races, replay, and legacy checkpoints.
The next increment integrates the timed step with the Rust queue.
[Contract and evidence](docs/phase-1/workflow-wait-contract.md) ·
[Checkpoint](docs/rades/workflow-wait-contract-state.json)

## F1-WORKFLOW-WAIT-ENGINE

The Rust runtime publishes and manually runs IR v4. SQLite v23 persists
a wait deadline, releases its worker lease, and resumes due steps in
bounded batches. Acceptance covers rollback, cancellation, replay,
concurrent workers, branch decisions, and a worker restart over HTTP.
The next increment edits and inspects timed waits in Studio.
[Engine and evidence](docs/phase-1/workflow-wait-engine.md) ·
[Checkpoint](docs/rades/workflow-wait-engine-state.json)

## F1-WORKFLOW-WAIT-STUDIO

Studio creates and edits timed waits, shows live UTC deadlines and
events, and retains pinned revisions in history and replay. Chromium
acceptance covers keyboard use on desktop and smartphone, legacy
publications, exact numbers, waiting, resumption and cancellation. The next
increment specifies deterministic branch joins for pure workflows.
[Studio and evidence](docs/phase-1/studio-workflow-wait.md) ·
[Checkpoint](docs/rades/studio-workflow-wait-state.json)

## F1-WORKFLOW-JOIN-CONTRACT

The proposed IR v5 adds named destination ports and a pure join step.
Each input resolves from its upstream checkpoint or a durable skip.
The SQLite model verifies declared output order, waits, concurrency,
rollback, cancellation, and pinned replay. The next increment
integrates the contract with the Rust runtime and validates recovery.
[Contract and evidence](docs/phase-1/workflow-join-contract.md) ·
[Checkpoint](docs/rades/workflow-join-contract-state.json)

## F1-WORKFLOW-JOIN-ENGINE

Rust publishes and manually runs IR v5. SQLite v24 records named inputs
and resolves them from committed checkpoints and branch decisions.
Acceptance covers worker restart over HTTP, concurrency, cancellation,
oversized output, rollback, migration, and pinned replay. The next
increment adds editing and inspection in Studio.
[Engine and evidence](docs/phase-1/workflow-join-engine.md) ·
[Checkpoint](docs/rades/workflow-join-engine-state.json)

## F1-WORKFLOW-JOIN-STUDIO

Studio edits named join inputs, shows their upstream ports, and
preserves the published order in execution and replay. Chromium
acceptance covers desktop and smartphone keyboard navigation,
incomplete connections, history, and compatibility. The next
increment specifies bounded batch processing and durable cursors.
[Studio and evidence](docs/phase-1/studio-workflow-join.md) ·
[Checkpoint](docs/rades/studio-workflow-join-state.json)

## F1-WORKFLOW-BATCH-CONTRACT

The proposed IR v6 divides a pinned input list into bounded batches.
Its SQLite model commits a durable cursor, retries the current batch,
and emits the ordered result only after completion. Acceptance
covers the 5/5/1 split, interrupted workers, cancellation, shared
capacity, and replay. The next increment integrates the Rust queue.
[Contract and evidence](docs/phase-1/workflow-batch-contract.md) ·
[Checkpoint](docs/rades/workflow-batch-contract-state.json)

## F1-WORKFLOW-BATCH-ENGINE

Rust publishes and manually runs IR v6. SQLite v25 persists the
cursor and completed ranges of pure batches. Tests verify a
worker restart after a committed range, pinned replay, capacity,
attempt budgets, rollback, and compatibility with the prior IR.
The next increment edits and inspects batch progress in Studio.
[Engine and evidence](docs/phase-1/workflow-batch-engine.md) ·
[Checkpoint](docs/rades/workflow-batch-engine-state.json)

## F1-WORKFLOW-BATCH-STUDIO

Studio edits the item path and batch size, displays the committed
cursor and intervals, and preserves the original revision on replay.
Chromium acceptance covers desktop and smartphone keyboard use,
validation, progress, cancellation, and previous workflow revisions.
The next increment specifies pinned pure subworkflow invocation.
[Studio and evidence](docs/phase-1/studio-workflow-batch.md) ·
[Checkpoint](docs/rades/studio-workflow-batch-state.json)

## F1-SUBWORKFLOW-CONTRACT

The proposed IR v7 calls a pinned pure publication and reserves
capacity for the bounded run tree at admission. Its SQLite model
verifies unique child admission, typed results, restart, concurrency,
capacity, cancellation, failure, and pinned replay. The next
increment integrates the contracts with the Rust runtime.
[Contract and evidence](docs/phase-1/subworkflow-contract.md) ·
[Checkpoint](docs/rades/subworkflow-contract-state.json)

## F1-SUBWORKFLOW-ENGINE

Rust publishes and manually runs IR v7 calls to pinned pure
publications. SQLite v26 reserves capacity for the tree and resumes
parents from the confirmed child. Acceptance covers restart,
concurrency, shared capacity, rollback, cancellation, and replay.
The next increment exposes the call and tree in Studio.
[Engine and evidence](docs/phase-1/subworkflow-engine.md) ·
[Checkpoint](docs/rades/subworkflow-engine-state.json)

## F1-SUBWORKFLOW-STUDIO

Studio configures a pinned subworkflow and displays related runs,
events, and results. Chromium acceptance covers keyboard use on
desktop and smartphone, managed child controls, cancellation,
and replay with pinned revisions. The next increment specifies
independent import and export for workflows.
[Studio and evidence](docs/phase-1/studio-subworkflow.md) ·
[Checkpoint](docs/rades/studio-subworkflow-state.json)

## F1-WORKFLOW-PORTABILITY-CONTRACT

The proposed portable bundle carries one pure publication and its
pinned dependencies. The SQLite model checks the digested contents,
read-only review, namespace conflicts, atomic import, and durable
receipts. The next increment integrates the format with the Rust API.
[Contract and evidence](docs/phase-1/workflow-portability-contract.md) ·
[Checkpoint](docs/rades/workflow-portability-contract-state.json)

## F1-WORKFLOW-PORTABILITY-ENGINE

The operator API exports pure workflow publications with pinned
dependencies and previews destination IDs. SQLite v27 creates the
publications and receipt atomically after confirmation for the exact
file and namespace. The next increment exposes the flow in Studio.
[Engine and evidence](docs/phase-1/workflow-portability-engine.md) ·
[Checkpoint](docs/rades/workflow-portability-engine-state.json)

## F1-WORKFLOW-PORTABILITY-STUDIO

An authenticated operator can download a saved revision, review the
exact bundle and destination, import publications, and run the
imported workflow separately. Chromium acceptance covers desktop
and smartphone. The next increment specifies history retention and
which durable references require protected runs.
[Studio and evidence](docs/phase-1/studio-workflow-portability.md) ·
[Checkpoint](docs/rades/workflow-portability-studio-state.json)

## F1-WORKFLOW-RUN-RETENTION-CONTRACT

The SQLite model covers opt-in expiration of details for independent
terminal runs, keeping a compact record and the event sequence
monotonic. Confirmed batches preserve replay, trigger receipts, child
runs and effect evidence. The next increment adds the Rust store and
validates migration and recovery before exposing an operator API.
[Contract and evidence](docs/phase-1/workflow-run-retention-contract.md) ·
[Checkpoint](docs/rades/workflow-run-retention-contract-state.json)

## F1-WORKFLOW-RUN-RETENTION-STORE

SQLite v28 adds a disabled-by-default retention policy, bounded
previews and atomic compaction receipts. Runtime checks protect
run identity, event cursors, replay, effect audit and subworkflow
links. The RADES will first reduce GitHub lookup cost after a
timeout while listing over one hundred open PRs. The next product
increment exposes the retention policy to authenticated operators.
[Store and evidence](docs/phase-1/workflow-run-retention-store.md) ·
[Checkpoint](docs/rades/workflow-run-retention-store-state.json)

## F1-RADES-GITHUB-ATTESTATION

The handoff checks the candidate directly and reads active PR
numbers through GraphQL pagination. A timeout during inventory
keeps the exact-head CI result and leaves the implementation
attempt budget untouched. Retention policy management is the
next product increment.
[Handoff and evidence](docs/phase-1/rades-github-attestation.md) ·
[Checkpoint](docs/rades/rades-github-attestation-state.json)

## F1-WORKFLOW-RUN-RETENTION-API

The operator configures retention and confirms a reviewed batch.
SQLite v29 binds freshly issued plans to the authenticated login
and workflow. A completed receipt supports idempotent retry by
the same operator after restart. HTTP acceptance covers forged
plans, policy changes and races with replay, effects and session
revocation. The next increment exposes the review in Studio.
[API and evidence](docs/phase-1/workflow-run-retention-api.md) ·
[Checkpoint](docs/rades/workflow-run-retention-api-state.json)

## F1-WORKFLOW-RUN-RETENTION-STUDIO

Studio configures the saved workflow’s retention policy, previews
bounded pages and requires explicit confirmation. The history
marks compacted records and closes an expired result when the
operator confirms its batch. Chromium checks desktop and mobile
behavior. The next increment specifies pure workflow expressions.
[Studio and evidence](docs/phase-1/studio-workflow-run-retention.md) ·
[Checkpoint](docs/rades/workflow-run-retention-studio-state.json)

## F1-WORKFLOW-EXPRESSIONS-CONTRACT

The IR v8 proposal adds a pure transform node with typed
expressions and snapshot-based field assignments. The SQLite
model verifies preview equality, deterministic errors, fencing
and replay. The next increment integrates Rust evaluation and
the authenticated preview.
[Contract and evidence](docs/phase-1/workflow-expressions-contract.md) ·
[Checkpoint](docs/rades/workflow-expressions-contract-state.json)

## F1-WORKFLOW-EXPRESSIONS-ENGINE

Rust evaluates the pure IR v8 transform through the normal worker
path and an authenticated preview. Tests cover typed output,
bounded evaluation, lease fencing, pinned replay, subworkflows,
bundle roundtrip and run retention. Studio expression authoring
is the next increment.
[Engine and evidence](docs/phase-1/workflow-expressions-engine.md) ·
[Checkpoint](docs/rades/workflow-expressions-engine-state.json)

## F1-WORKFLOW-EXPRESSIONS-STUDIO

The visual editor creates IR v8 transforms with a builder for
common operations and direct AST editing. Operators can compare
an authenticated preview with persisted run output. Chromium
acceptance covers typing, keyboard use, desktop and smartphone,
and revision compatibility. The next increment specifies manual
execution through a selected node.
[Studio and evidence](docs/phase-1/studio-workflow-expressions.md) ·
[Checkpoint](docs/rades/workflow-expressions-studio-state.json)

## F1-WORKFLOW-PARTIAL-EXECUTION-CONTRACT

The SQLite reference model plans a manual run through one
selected node on a fixed publication. The run keeps only its
ancestors and destination in the queue, uses its own input and
checkpoints, and reserves external effects for eligible full
runs. The next increment integrates the Rust queue and the
authenticated entry point.
[Contract and evidence](docs/phase-1/workflow-partial-execution-contract.md) ·
[Checkpoint](docs/rades/workflow-partial-execution-contract-state.json)

## F1-WORKFLOW-PARTIAL-EXECUTION-ENGINE

SQLite v30 stores a pinned execution projection and only queues
its selected steps. The operator API exercises conditional
destinations, resume, replay and effect isolation through the
normal Rust queue. The next increment exposes the action,
scope and result in Studio.
[Engine and evidence](docs/phase-1/workflow-partial-execution-engine.md) ·
[Checkpoint](docs/rades/workflow-partial-execution-engine-state.json)

## F1-WORKFLOW-PARTIAL-EXECUTION-STUDIO

Operators can run a published revision through a selected node.
Studio marks the projection, displays the target outcome and
keeps the same scope on replay. Chromium acceptance covers
skipped destinations, full runs, the saved revision gate,
late responses and retries with an unchanged request key.
The next increment specifies deterministic selection among
multiple named routes.
[Studio and evidence](docs/phase-1/studio-workflow-partial-execution.md) ·
[Checkpoint](docs/rades/workflow-partial-execution-studio-state.json)

## F1-WORKFLOW-SWITCH-CONTRACT

The IR v9 reference model selects one named route from ordered typed
rules and a fallback. SQLite tests cover fanout, join input disposition,
partial scope, pinned replay and fenced recovery. The next increment
integrates the contract with the Rust worker and operator API.
[Contract and evidence](docs/phase-1/workflow-switch-contract.md) ·
[Checkpoint](docs/rades/workflow-switch-contract-state.json)

## F1-WORKFLOW-SWITCH-ENGINE

Rust executes the IR v9 Switch and commits its named route with the
step checkpoint, output and downstream input transitions. The HTTP
acceptance covers partial execution, pinned replay and closed bundles
that include a Switch child. The next increment adds Studio editing
and inspection of named routes.
[Engine and evidence](docs/phase-1/workflow-switch-engine.md) ·
[Checkpoint](docs/rades/workflow-switch-engine-state.json)

## F1-WORKFLOW-SWITCH-STUDIO

Operators can edit named rules and fallback, change priority, and wire
a Switch to ordinary nodes and join inputs. The result and history
show the named route from the pinned run. Partial execution marks
connections outside the projection. The next increment specifies
durable delivery of terminal failures to an explicitly configured
handler workflow.
[Studio and evidence](docs/phase-1/studio-workflow-switch.md) ·
[Checkpoint](docs/rades/workflow-switch-studio-state.json)

## F1-WORKFLOW-FAILURE-HANDLER-CONTRACT

The contract reserves capacity at admission and records a sanitized
delivery when a bound source reaches dead letter. A versioned binding,
the source-run key and a bounded SQLite outbox govern recovery,
revocation and admission of a single pure handler. The Rust store
and workflow scheduler are the next increment.
[Contract and evidence](docs/phase-1/workflow-failure-handler-contract.md) ·
[Checkpoint](docs/rades/workflow-failure-handler-contract-state.json)

## F1-WORKFLOW-FAILURE-HANDLER-ENGINE

The Rust queue stores versioned bindings and reserves delivery capacity
for eligible sources. SQLite v32 records terminal failure and delivery
together. Worker polling admits a single handler with a pinned revision
and a sanitized input. The next increment exposes binding management
and relationship inspection through the local operator API.
[Engine and evidence](docs/phase-1/workflow-failure-handler-engine.md) ·
[Checkpoint](docs/rades/workflow-failure-handler-engine-state.json)

## F1-WORKFLOW-FAILURE-HANDLER-API

An authenticated operator can bind or revoke a handler on a fixed
source revision, compare the binding generation and inspect the audit
history. Run details expose source and handler relationships. The next
increment makes these controls and related-run navigation available in
Studio.
[Operator API and evidence](docs/phase-1/workflow-failure-handler-api.md) ·
[Checkpoint](docs/rades/workflow-failure-handler-api-state.json)

## F1-WORKFLOW-FAILURE-HANDLER-STUDIO

Studio reviews a handler binding against the selected published
revision and generation. Operators can revoke the binding, inspect
the audit and open either run in a failure relationship. The source
can receive a bounded live update after it reaches dead letter.
The next task specifies node inspection from real execution inputs
and outputs with provenance.
[Studio and evidence](docs/phase-1/studio-workflow-failure-handler.md) ·
[Checkpoint](docs/rades/workflow-failure-handler-studio-state.json)

## F1-WORKFLOW-NODE-INSPECTION-CONTRACT

The inspection contract keeps node identity, port provenance and
payload tied to the exact published run. It retrieves a single
checkpoint on demand and distinguishes pending, skipped, failed,
expired and excluded states. The next increment exposes the bounded
read through the authenticated local API.
[Contract and evidence](docs/phase-1/workflow-node-inspection-contract.md) ·
[Checkpoint](docs/rades/workflow-node-inspection-contract-state.json)

## F1-WORKFLOW-NODE-INSPECTION-API

The operator API reads one pinned step and optional checkpoint from
the same SQLite snapshot. Input provenance follows the durable
projection or its legacy equivalent. HTTP validation covers partial
scope, named routes, pinned child runs and expired details. The next
increment brings this inspection into Studio.
[API and evidence](docs/phase-1/workflow-node-inspection-api.md) ·
[Checkpoint](docs/rades/workflow-node-inspection-api-state.json)

### Node inspection in Studio

Operators can inspect an executed node from run history, select a recorded
input port, or read one output checkpoint. Studio scopes the request to the
run's publication and distinguishes skipped nodes from nodes outside a partial
projection. The next increment specifies separate draft and publication lifecycles.
[Studio and evidence](docs/phase-1/workflow-node-inspection-studio.md) ·
[Checkpoint](docs/rades/workflow-node-inspection-studio-state.json)

### Draft and publication lifecycle

The proposed lifecycle stores editable drafts by generation and publishes a
reviewed generation as an immutable revision. A disposable SQLite model
covers optimistic concurrency, compatible direct publication and
receipt recovery following a lost response. Next, implement the store
behind the existing publication boundary.
[Contract and evidence](docs/phase-1/workflow-publication-contract.md) ·
[Checkpoint](docs/rades/workflow-publication-contract-state.json)

### SQLite workflow draft store

SQLite migration 33 adds editable generations and durable publication receipts.
Direct publication and draft publication use the same revision transaction.
The next increment exposes draft operations to authenticated operators.
[Store and evidence](docs/phase-1/workflow-publication-store.md) ·
[Checkpoint](docs/rades/workflow-publication-store-state.json)

### Workflow draft API

The authenticated operator API saves a draft without making it executable and
publishes a reviewed generation under compare-and-swap preconditions. It
recovers the same publication receipt following a lost response.
Next, surface separate save and publish actions in Studio.
[API and evidence](docs/phase-1/workflow-publication-api.md) ·
[Checkpoint](docs/rades/workflow-publication-api-state.json)

### Workflow draft publication in Studio

An operator can save a draft separately from publication, reopen it by ID,
review a saved generation and recover a publication receipt after an
ambiguous response. Draft-mode runs use the shown published revision.
Next, specify an operator catalogue for discovering saved drafts.
[Studio and evidence](docs/phase-1/workflow-publication-studio.md) ·
[Checkpoint](docs/rades/workflow-publication-studio-state.json)

### Workflow draft catalogue contract

The operator catalogue specification uses bounded keyset pagination and
separates current public revision from the receipt of the current draft
generation. The SQLite reference model covers unpublished drafts and
inserts between pages. Next, implement the authenticated metadata listing.
[Contract and evidence](docs/phase-1/workflow-draft-catalog-contract.md) ·
[Checkpoint](docs/rades/workflow-draft-catalog-contract-state.json)

### Operator workflow draft catalogue

The authenticated HTTP catalogue exposes bounded draft metadata and an
ID cursor while preserving the public workflow list. SQLite joins the
current public revision and the receipt for the saved generation in
the same query. Next, add catalogue navigation to the Studio library.
[API and evidence](docs/phase-1/workflow-draft-catalog-api.md) ·
[Checkpoint](docs/rades/workflow-draft-catalog-api-state.json)

### Workflow draft catalogue in Studio

The Studio library opens and pages through operator-only draft metadata.
Choosing an entry fetches the current generation while the publication
library remains separate. The next increment specifies read-only
comparison of a saved generation with a pinned publication.
[Studio and evidence](docs/phase-1/workflow-draft-catalog-studio.md) ·
[Checkpoint](docs/rades/workflow-draft-catalog-studio-state.json)

### Workflow revision comparison contract

The read-only comparison specification pairs an explicit saved draft
generation and public revision. Ordered pages communicate changed
nodes, fields and connections while keeping payload values in the
source documents. Next, qualify the comparison against production
SQLite snapshots.
[Contract and evidence](docs/phase-1/workflow-revision-comparison-contract.md) ·
[Checkpoint](docs/rades/workflow-revision-comparison-contract-state.json)

### Durable workflow revision comparison

The Rust store compares a saved generation with a pinned publication from
one SQLite query. It returns bounded metadata pages under operator scope
and detects a stale generation before returning changes. Next, expose
the read through the authenticated local API.
[Store and evidence](docs/phase-1/workflow-revision-comparison-store.md) ·
[Checkpoint](docs/rades/workflow-revision-comparison-store-state.json)

### Workflow comparison API

The authenticated operator route compares one draft generation with an
explicit public revision and returns bounded pages of changes. An older
revision remains comparable after a new publication. A changed draft
generation returns a conflict. Next, display the comparison in Studio.
[API and evidence](docs/phase-1/workflow-revision-comparison-api.md) ·
[Checkpoint](docs/rades/workflow-revision-comparison-api-state.json)

### Workflow comparison in Studio

Studio compares a saved generation against a selected public revision
and displays change metadata in pages. Editing or switching context
clears the comparison. Next, specify restoring a historical revision
as a new draft generation while preserving the active publication.
[Studio and evidence](docs/phase-1/workflow-revision-comparison-studio.md) ·
[Checkpoint](docs/rades/workflow-revision-comparison-studio-state.json)

### Restore a historical revision to a draft

The restoration contract copies an explicit historical publication into a
new draft generation. The SQLite reference model covers publication and
run preservation, a durable receipt, concurrent confirmation and rollback.
Next, implement the restoration transaction in the draft store.
[Contract and evidence](docs/phase-1/workflow-revision-restore-contract.md) ·
[Checkpoint](docs/rades/workflow-revision-restore-contract-state.json)

### Durable workflow revision restoration

SQLite migration 34 adds durable restoration receipts. A restoration
copies a historical revision into a new draft generation with
publication and generation preconditions. The transaction preserves
the active publication and existing runs. Next, expose confirmation
and receipt recovery through the authenticated operator API.
[Store and evidence](docs/phase-1/workflow-revision-restore-store.md) ·
[Checkpoint](docs/rades/workflow-revision-restore-store-state.json)

### Workflow revision restoration API

An authenticated operator can confirm one published source and recover
its restoration receipt using the same request key and selectors. A
loopback test verifies conflicts, restart recovery and preservation of
the active publication and run. Next, add an explicit Studio review
with safe receipt recovery and no implicit publication.
[API and evidence](docs/phase-1/workflow-revision-restore-api.md) ·
[Checkpoint](docs/rades/workflow-revision-restore-api-state.json)

### Workflow revision restoration in Studio

Studio reviews the requested source, the active publication and the
expected draft generation before restoring. A lost response can be
retried with the same confirmation, and a newer draft stays untouched.
A workflow change discards old responses in the editor. Next, qualify
comparison, restoration, publication and pinned execution together.
[Studio and evidence](docs/phase-1/workflow-revision-restore-studio.md) ·
[Checkpoint](docs/rades/workflow-revision-restore-studio-state.json)

### Integrated qualification of the local revision lifecycle

The browser acceptance follows one workflow through comparison,
restoration, an explicit new publication and replay of an earlier
partial run after a server restart. The original and new runs stay bound
to their own publications. The next increment refreshes the local
runtime and graph performance measurements against the qualified SHA.
[Qualification and evidence](docs/phase-1/workflow-revision-lifecycle-qualification.md) ·
[Checkpoint](docs/rades/workflow-revision-lifecycle-qualification-state.json)

### Local runtime and Studio performance baseline

The integrated SQLite candidate has reproducible debug and release
measurements for startup, latency, throughput, CPU, RSS, state growth,
and Studio graph loading. The next increment specifies distributed queue
semantics and a comparable workload while retaining SQLite locally.
[Benchmark and samples](docs/phase-1/local-performance-baseline.md) ·
[Checkpoint](docs/rades/local-performance-baseline-state.json)

### Optional distributed queue contract

The contract preserves the existing workflow and execution ports. It
specifies lease fencing, authorization, cursor ordering and a comparative
SQLite/PostgreSQL acceptance workload. SQLite remains the local default.
Next, validate the contract with a bounded PostgreSQL probe.
[Contract and acceptance](docs/phase-1/distributed-queue-contract.md) ·
[Checkpoint](docs/rades/distributed-queue-contract-state.json)

### PostgreSQL queue correctness probe

The isolated local experiment verifies independent claims, fencing,
input signatures, run-scoped cursors and checkpoint recovery after a
PostgreSQL restart. The next increment measures equivalent durability
and workload conditions across the SQLite and PostgreSQL substrates.
[Probe and evidence](docs/phase-1/distributed-postgres-probe.md) ·
[Checkpoint](docs/rades/distributed-postgres-probe-state.json)

### Comparable local queue substrate measurements

The isolated experiment records SQLite and PostgreSQL admissions,
execution commits, CPU, RSS and lease recovery under the same synthetic
load and local durability conditions. The next increment translates the
contract and evidence into an optional adapter plan for the product.
[Benchmark and evidence](docs/phase-1/distributed-queue-comparable-benchmark.md) ·
[Checkpoint](docs/rades/distributed-queue-comparable-benchmark-state.json)

### Optional PostgreSQL adapter implementation plan

The plan starts from reusable workflow and queue contracts exercised by
SQLite. It keeps the experimental PostgreSQL path explicit and bounds its
first acceptance slice to pure workflows and local worker coordination.
[ADR 0032](docs/decisions/0032-optional-postgres-queue-adapter.md) ·
[Checkpoint](docs/rades/distributed-adapter-plan-state.json)

### Shared durable queue port contract

The SQLite reference now exercises six existing durable queue scenarios
through the workflow, queue, and event ports. The next increment reviews
PostgreSQL driver options and their dependencies against this contract.
[Contract suite](docs/phase-1/distributed-queue-port-contract-tests.md) ·
[Checkpoint](docs/rades/distributed-queue-port-contract-tests-state.json)

### Optional PostgreSQL driver review

The local review resolved and compiled three candidate graphs. It
exercised the synchronous driver through a Tokio blocking task against
a disposable Unix-socket PostgreSQL cluster. The next increment
qualifies pure publication and admission behind explicit opt-in.
[Driver review](docs/phase-1/distributed-postgres-driver-review.md) ·
[Checkpoint](docs/rades/distributed-postgres-driver-review-state.json)

### Optional PostgreSQL admission

The PostgreSQL laboratory can publish immutable revisions and admit pure
manual/set workflows using an explicitly enabled Cargo feature. SQLite
remains the default. The next increment covers durable worker leases
under the same opt-in boundary.
[Admission contract](docs/phase-1/distributed-postgres-pure-admission.md) ·
[Checkpoint](docs/rades/distributed-postgres-pure-admission-state.json)

### Optional PostgreSQL worker leases

The local PostgreSQL laboratory can claim and recover pure nodes with
database-time fencing and atomic output and events. The next increment
completes the shared queue port for the pure workflow slice.
[Lease contract](docs/phase-1/distributed-postgres-lease-store.md) ·
[Checkpoint](docs/rades/distributed-postgres-lease-store-state.json)

### Optional PostgreSQL queue port

The PostgreSQL laboratory implements the shared queue port for pure
workflows, including history, cancellation and replay. Five common
contracts ran on SQLite and PostgreSQL. The next increment verifies
independent local workers and their recovery after process loss.
[Queue port](docs/phase-1/distributed-postgres-pure-queue-port.md) ·
[Checkpoint](docs/rades/distributed-postgres-pure-queue-port-state.json)

### Optional local PostgreSQL worker recovery

Two independent worker processes finished pure workflows over a private
Unix socket. After the first process was killed, the surviving process
recovered its lease and confirmed a durable result. The next task
qualifies local startup and database role boundaries.
[Local worker proof](docs/phase-1/distributed-postgres-local-workers.md) ·
[Checkpoint](docs/rades/distributed-postgres-local-workers-state.json)

### Optional local PostgreSQL authority

The socket laboratory qualifies distinct database roles and fails closed
for explicit unavailable PostgreSQL configuration. The worker role
remains read-only until an authenticated principal is bound to the lease.
[Role matrix](docs/decisions/0032-optional-postgres-queue-adapter.md#autoridade-do-laboratório-local) ·
[Checkpoint](docs/rades/distributed-postgres-local-authority-contract-state.json)

### Optional PostgreSQL authenticated worker sessions

The trusted local broker binds each lease to its worker's authenticated
database role. Two peer-authenticated roles passed the cross-principal
fencing checks. The next increment tests authenticated recovery after
database and connection loss.
[Worker identity](docs/phase-1/distributed-postgres-authenticated-worker-identity.md) ·
[Checkpoint](docs/rades/distributed-postgres-authenticated-worker-identity-state.json)

### Optional PostgreSQL broker recovery

The authenticated broker recovered pure work after an immediate database
shutdown and explicit reconnection. The next task reconciles local
qualification evidence and remaining production gates.
[Recovery proof](docs/phase-1/distributed-postgres-local-authority-recovery.md) ·
[Checkpoint](docs/rades/distributed-postgres-local-authority-recovery-state.json)

### PostgreSQL laboratory qualification review

The evidence review covers pure workflows, runtime parity, identity,
worker interruption, database shutdown and dependency scope. SQLite
remains the product default. Production promotion retains its gates.
The next experiment measures both pure Rust ports at the same durability.
[Qualification review](docs/phase-1/distributed-postgres-lab-qualification-review.md) ·
[Checkpoint](docs/rades/distributed-postgres-lab-qualification-review-state.json)

### Comparable runtime measurements of the pure queue port

The Rust ports were measured with the same synthetic workflow and durable
local settings. Debug and release samples record latency, throughput,
client and server resources separately. The next task specifies the
multi-host experiment while preserving deployment gates.
[Runtime benchmark](docs/phase-1/distributed-postgres-pure-port-benchmark.md) ·
[Checkpoint](docs/rades/distributed-postgres-pure-port-benchmark-state.json)

### Multi-host PostgreSQL experiment specification

The experiment defines a private topology, authenticated roles, seven
failure and load scenarios, and measurable criteria. Executing it
requires authorized hosts, credentials and an agreed budget. The
experimental promotion gate remains in place.
[Experiment specification](docs/phase-1/distributed-postgres-multihost-experiment-spec.md) ·
[Checkpoint](docs/rades/distributed-postgres-multihost-experiment-spec-state.json)

### Executor qualification readiness

The preparation runbook covers local delegated Linux, the gated
PostgreSQL topology, and an isolated execution design reusable across
projects. Both Phase 1 execution gates remain recorded in the PR #160
checkpoint. [Runbook](docs/phase-1/executor-readiness.md)

### Cloud Only preparation

The cloud qualification adds opt-in authenticated PostgreSQL transport,
repeatable same-host TLS tests, offline Hermes bundle checks, and a
capability probe for the existing GitHub-hosted runner. Real Hermes
execution and the PostgreSQL multi-host matrix retain their existing gates.
[Qualification](docs/phase-1/cloud-only-execution.md) ·
[Evidence](docs/phase-1/evidence/cloud-only-execution.json)

### Cloud Only PostgreSQL multi-host qualification

The approved PostgreSQL experiment passed all 21 H1–H7 repetitions on
two independent GitHub-hosted Linux runners with private routing and
mutual TLS. Both jobs completed teardown. This qualifies the
experimental workload and keeps PostgreSQL opt-in. The RADES advances
to 149 of 150 tasks with the Hermes qualification pending.
[Operational results](docs/phase-1/distributed-postgres-tailnet-lab.md#qualificação-operacional-concluída) ·
[Checkpoint](docs/rades/distributed-postgres-multihost-experiment-spec-state.json)

### Cloud Only Hermes ACP operational qualification

The approved text ACP bundle completed a real turn on a delegated
GitHub-hosted Linux runner. The experiment cancelled active generation,
recovered the same slot following a forced interruption and verified
process and bundle cleanup. The operational RADES plan records 150 of
150 completed tasks. Product activation retains its deployment controls.
[Qualification](docs/phase-1/hermes-acp-hosted-qualification.md) ·
[Checkpoint](docs/rades/distributed-postgres-multihost-experiment-spec-state.json)
