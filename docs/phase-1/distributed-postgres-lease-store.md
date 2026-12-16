# Optional PostgreSQL leases for pure workflows

The experimental store migrates its schema from version 1 to version 2
inside one transaction. Existing revisions, runs and events survive the
upgrade. Version 2 adds worker identity, epoch, deadline, attempt,
output, failure, terminal time and event attribution. The SQLite build
and HTTP composition remain the product defaults.

## Authority and recovery

The laboratory serializes writers with the queue metadata lock. Each
heartbeat, completion and failure takes the step lock, checks its worker
and epoch, and reads PostgreSQL wall time after both locks. A lease is
valid strictly before its deadline. Attempt counts come from the database.
Rejected stale mutations leave step state, deadline, output and events
unchanged.

Claiming sweeps expired leases and returns a ready step with its pinned
workflow revision and durable input. Completion commits output, successor
readiness and corresponding events together. A transient failure schedules
a bounded retry, and an exhausted lease or permanent failure puts the run
in dead letter and cancels pending sibling steps. Run events retain their
sequence across admissions and worker transitions. The writer lock favors
simple transactional invariants at this stage. Parallel write performance,
full execution port integration and remote operation require separate
qualification.

## Local verification

Use a network-isolated environment with local PostgreSQL 17 binaries and
the locked Rust dependencies available offline.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract leases --bin-dir /path/to/postgresql/17/bin
python3 tests/postgres_pure_admission_smoke.py --bin-dir /path/to/postgresql/17/bin
```

Each run provisions an independent cluster with peer authentication and
a private Unix socket. The lease contract seeds a schema-version-1 run before
upgrading, races two connections for that run, injects an event failure,
and observes PostgreSQL report the worker waiting on a lock while the
lease is still live. The test holds the lock past the deadline for
heartbeat, completion and failure. It checks stale rejection and unchanged
state, then recovers the work with a new epoch and validates dead letter
at the attempt limit. A later scenario exercises transient backoff and
permanent failure.

[Parent admission contract](distributed-postgres-pure-admission.md) ·
[Execution port contract](distributed-queue-port-contract-tests.md) ·
[Evidence](evidence/distributed-postgres-lease-store.json) ·
[Checkpoint](../rades/distributed-postgres-lease-store-state.json)
