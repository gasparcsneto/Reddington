# Optional PostgreSQL backend for the pure queue port

The experimental PostgreSQL schema migrates to version 3 to retain replay
lineage and index workflow run history. The adapter satisfies
`WorkflowStore`, `ExecutionQueue` and `ExecutionEvents` for IR 1 workflows
built from manual and set nodes. Application startup and HTTP composition
continue to use the default SQLite store.

`run` reads the run and its steps from a repeatable-read snapshot. Output
exposes terminal nodes while each step retains its checkpoint. History is
paged by run identifier and scoped to the workflow. Statistics use a
single query. Replay pins the source's revision and input and commits the
new admission and lineage event in one transaction. Cancel serializes
against worker completion, fences pending leases and records one terminal
event. Claim, heartbeat, completion and failure defer lease timing to the
PostgreSQL server.

## Qualification

The local socket fixture upgraded a version-2 schema containing an existing
run. It then ran five common SQLite/PostgreSQL port cases against fresh
stores. The cases cover pinned revision and event ordering after reopening,
exclusive claim, backpressure and idempotency, cancel and replay, and
concurrent cancel versus completion. The PostgreSQL fixture also verified
history pagination and lease clock authority. PostgreSQL retains a separate
lock-contention test to exercise expiry with the database clock. SQLite
retains its deterministic tests with a controlled clock.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract queue --bin-dir /path/to/postgresql/17/bin
python3 tests/postgres_pure_admission_smoke.py --contract leases --bin-dir /path/to/postgresql/17/bin
python3 tests/postgres_pure_admission_smoke.py --contract admission --bin-dir /path/to/postgresql/17/bin
```

Independent worker processes, controlled process loss and operational
performance remain separate qualification steps.

[Lease evidence](distributed-postgres-lease-store.md) ·
[Evidence](evidence/distributed-postgres-pure-queue-port.json) ·
[Checkpoint](../rades/distributed-postgres-pure-queue-port-state.json)
