# Optional PostgreSQL publication and admission

The library's `postgres-experimental` Cargo feature adds the reviewed
synchronous `postgres 0.19.15` dependency. The default build uses SQLite.
The application has no PostgreSQL backend selector. A laboratory caller
runs `postgres_admission::migrate` explicitly with schema privileges and
supplies a connected client to `PostgresAdmissionStore::attach`. The caller
owns authentication, transport, connection deadlines and blocking-thread
placement. The local probe uses peer authentication on a Unix socket.

## Storage and transaction boundaries

The versioned `reddington_pure` schema stores immutable workflow revisions,
a current revision pointer, admitted runs, initial steps and run-scoped
events. Publication checks the expected revision while holding the workflow
row lock. A single admission lock serializes the capacity check and
idempotency lookup across independent connections. The admitted revision
stays pinned when a later publication advances the current pointer.
Idempotency compares serialized input and any explicit revision. Storing the
input as text preserves the distinction between JSON `1` and `1.0`.
Admission commits the run, its initial steps and `run.queued` together.

The store accepts IR 1 workflows containing only manual and set nodes.
Unsupported workflows return `Forbidden` before inserting a run. Errors
returned by the adapter expose at most the SQLSTATE. The global admission
lock trades lower write concurrency for a simple capacity invariant.
The laboratory has yet to qualify worker execution, lease fencing, recovery,
remote coordination or production role grants.

## Reproduction

Run the following inside a network-isolated environment with PostgreSQL
17's local binaries and the locked crates available offline.

```sh
cargo check --locked --offline --all-targets --features postgres-experimental
python3 tests/postgres_pure_admission_smoke.py --bin-dir /path/to/postgresql/17/bin
```

The smoke runner creates and removes its own socket-only PostgreSQL cluster.
The Rust test verifies schema initialization, publication and admission
races, pinned revisions, idempotency, cursor scope, initial step state,
capacity and rollback after an injected event-write failure. The same
fixture checks rejection before a run insert by injecting a separate
insert failure and requiring the adapter to return `Forbidden`.
The GitHub workflow checks feature compilation. The disposable cluster
test runs separately with local PostgreSQL binaries.

The [driver and license review](distributed-postgres-driver-review.md)
covers the selected driver and its resolved Linux dependencies. The
[lock inventory](../../audit/licensing/postgres-experimental-dependencies.csv)
checks all 58 additional archive checksums and distinguishes the 41 active
Linux package versions from the remaining platform entries. The
[license texts](../../audit/licensing/postgres-experimental-third-party.txt)
preserve the terms used, including the applicable Unicode terms. Apple
framework crates carry upstream notes about SDK derivation. Any future use
of that platform graph needs a distribution review and platform validation.
[The execution port contract](distributed-queue-port-contract-tests.md)
continues to apply to the worker increment. The [checkpoint](../rades/distributed-postgres-pure-admission-state.json)
records the predecessor and next task.
