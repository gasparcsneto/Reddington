# Local PostgreSQL worker recovery

Two Rust worker processes used the shared pure queue port against a
disposable PostgreSQL 17.12 cluster. The cluster used peer authentication
and a Unix socket inside a network-isolated environment. The fixture
submitted two synthetic manual/set runs. Each process acquired a distinct
run. The test sent SIGKILL to its own first worker after the claim and
confirmed that the surviving worker finished both runs.

The interrupted run persisted one expiration, a new claim for the same
node with epoch and attempt two, one successful transition for that node and an
ordered terminal event. The independent run completed on its first
attempt. From sending SIGKILL to observing the recovered run durably
succeeded, the elapsed time was 5,004 ms with a configured 5,000 ms lease.
This is one debug-build sample including polling and the remaining work
after reclaim. The fixture measures a private single-host topology.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract workers --bin-dir /path/to/postgresql/17/bin
```

The test harness launches and cleans up both processes. SQLite remains
the application default. Production startup selection, role separation
and multi-host recovery have separate acceptance criteria.

[Port contract](distributed-postgres-pure-queue-port.md) ·
[Evidence](evidence/distributed-postgres-local-workers.json) ·
[Checkpoint](../rades/distributed-postgres-local-workers-state.json)
