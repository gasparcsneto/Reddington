# ADR 0005 · Local effects and ACP process isolation

Status: accepted for the single-operator deployment in Phase 1.

## Effect broker

The API records a pending reservation for an existing agent turn and a successful
workflow run. A local operator policy grants the tool to one or more exact
`(profile, workflow, revision)` tuples. The operator grants compensation
separately in the policy and approves each operation individually. Requests
cannot introduce addresses, credentials, payload scripts or filesystem paths.

SQLite commits the approval, queue state and corresponding audit event in one
transaction. A single leased dispatch is allowed per database. The three-second
lease exceeds the one-second socket deadline. The dispatcher uses a monotonic
fence in SQLite and rejects expired ownership on settlement. An expired or
failed delivery may have committed at the receiver. An operator can enable
retries when the receiver atomically deduplicates the supplied key with its own
effect. A permanently failed or ambiguous outcome goes to dead letter. The
initial adapter uses one absolute Unix socket defined by the operator. Use a
socket in a directory writable only by the operator or the trusted service.

Local fencing protects SQLite state. A receiver can still accept a stale
request, and arbitrary external effects have no exactly-once guarantee. A
confirmed reservation can have one compensating release with its own key and
approval. The broker does not perform compensation automatically. The status
API exposes the operation and scope. Audit entries contain transition type,
timestamp and a coarse local actor role. Per-person identity and integrity
protection for audit records require a deployment authentication boundary.

## ACP and providers

The ACP supervisor runs as a local CLI. The web process exposes its bounded
deterministic provider and pure tools. ACP runs through Bubblewrap with private
namespaces, a fresh or explicitly supplied writable profile, explicit read-only
runtime mounts and no connection to the host network. The peer receives a
minimal environment, and tools requested through ACP client capabilities fail
closed. CPU time, virtual address space, file size, file descriptors and wall
clock have per-process or per-request bounds. Aggregate RAM, CPU and process
limits require separate controls. Treat explicit operator mounts as readable
by the peer. Provision a dedicated profile without credentials for offline
validation.

Configure model routes explicitly by profile. The external adapter streams
bounded ACP events and forwards nonnegative token counters reported by the
peer. It exposes an input byte limit. The actual context window remains
unknown when the peer does not supply it. No automatic provider fallback is
configured. A future local model can use a separately approved endpoint
boundary with authentication and policy. Redis, PostgreSQL and JetStream
remain optional infrastructure.

### Local text-only experiment

With the pinned Hermes and a 4,096-token llama.cpp model, the `custom`
provider refused the turn at the Hermes minimum context check. The
`lmstudio` adapter with explicit context produced a streamed text turn
against the compatible loopback endpoint. The supervisor received
`cancelled` when it requested cancellation after the first text chunk.
The caller cannot use the cancelled response's counters for billing or
budget reconciliation until the integration can attribute them to the
current turn. The test uses a dedicated profile with no toolsets or MCP
servers and keeps it inside the namespace. Any operational route must
validate the pinned runtime and the endpoint's effective window, bound
process and model-slot lifetime, and enforce the text-only policy.
[Experiment](../phase-1/hermes-acp-local-text-probe.md)

### Governed local ACP route

The contract proposes two separate Unix sockets. The Hermes loopback
listener reaches the broker's input socket. Only the trusted broker
can reach the model socket. A direct shared-loopback model would let
the ACP peer bypass admission and accounting. The pinned llama.cpp
binary passed a health and context check through its Unix socket. The
broker boundary, aggregated cgroup limits and recovery after
cancellation are acceptance gates for the operational route.
[Contract and acceptance](../phase-1/hermes-acp-local-boundary.md)

The first broker implementation consumes one chat admission, uses the
same backend connection for context preflight and generation, and only
commits streaming usage after a valid terminal frame. Local fixtures
verify failure paths and a pinned llama.cpp instance confirmed the
Unix-socket round trip. Capsule lifecycle and aggregate enforcement
remain part of the supervisor increment.
[Broker implementation and evidence](../phase-1/hermes-acp-local-broker.md)

A launcher joins the attempt cgroup before executing its target. A
durable local reservation spans process shutdown, an empty cgroup
check and private profile removal. Recovery uses the same recorded
deployment scope. The read-only executor rejected activation. The
separate laboratory transport routed real ACP text through Bubblewrap
and the two Unix socket endpoints.
[Reservation and transport evidence](../phase-1/hermes-acp-local-supervision-core.md)

The opt-in operator command now composes the lifecycle controls,
relay and broker. It verifies an operator-approved read-only
inventory and defers consumption of input until both processes
and the ACP session are ready. The final receipt follows cleanup.
Aggregate qualification remains an activation milestone for use
by authenticated product profiles.
[Operator route and validation](../phase-1/hermes-acp-local-operator.md)
