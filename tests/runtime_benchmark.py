"""Local durable runtime benchmark. Use a fresh database and an explicit build profile."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import statistics
import tempfile
import time

from process_smoke import api
from server_harness import launch


def file_bytes(database):
    return sum(file.stat().st_size for file in database.parent.glob("work.sqlite*"))


def process_sample(pid):
    status = Path(f"/proc/{pid}/status").read_text()
    rss = next(int(line.split()[1]) for line in status.splitlines() if line.startswith("VmRSS:"))
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return rss, int(fields[11]) + int(fields[12])


def workflow(count):
    ids = [f"step-{n}" for n in range(count)]
    return {
        "id": "benchmark", "name": "Benchmark", "schema_version": 1,
        "nodes": [{"id": ids[0], "kind": "manual"}] + [
            {"id": node, "kind": "set", "fields": {"checked": True}} for node in ids[1:]
        ],
        "edges": [{"from": before, "to": after} for before, after in zip(ids, ids[1:])],
    }


def wait_run(base, run, last_node):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        data = api(base, f"/api/runs/{run}")
        if data["state"] == "succeeded":
            assert data["output"][last_node]["checked"] is True
            return
        assert data["state"] in ("queued", "running"), data["state"]
        time.sleep(0.02)
    raise TimeoutError("benchmark workflow did not finish")


def measure(args):
    import os

    binary = (args.target / args.build / "reddington").resolve()
    if not binary.is_file():
        raise SystemExit(f"build the requested profile first: {binary}")
    with tempfile.TemporaryDirectory(prefix="reddington-performance-") as directory:
        database = Path(directory) / "work.sqlite"
        started = time.perf_counter()
        with launch(binary, database, include_pid=True) as (base, pid):
            startup = time.perf_counter() - started
            api(base, "/api/workflows", {"workflow": workflow(args.nodes)})
            initial_size = file_bytes(database)
            idle_rss, idle_cpu = process_sample(pid)

            def execute(_):
                before = time.perf_counter()
                run = api(base, "/api/runs", {"workflow_id": "benchmark"})["run_id"]
                wait_run(base, run, f"step-{args.nodes - 1}")
                return (time.perf_counter() - before) * 1000, run

            start = time.perf_counter()
            with ThreadPoolExecutor(max_workers=args.concurrency) as callers:
                results = list(callers.map(execute, range(args.runs)))
            elapsed = time.perf_counter() - start
            unique_runs = len({run for _, run in results})
            if unique_runs != args.runs:
                raise AssertionError("benchmark submissions did not yield distinct completed runs")
            final_rss, final_cpu = process_sample(pid)
            growth = file_bytes(database) - initial_size

        started = time.perf_counter()
        with launch(binary, database) as base:
            wait_run(base, results[-1][1], f"step-{args.nodes - 1}")
        restart = time.perf_counter() - started

    times = sorted(ms for ms, _ in results)
    return {
        "build": args.build, "runs": args.runs, "nodes": args.nodes,
        "unique_completed_runs": unique_runs, "errors": 0, "timeouts": 0,
        "persisted_run_rechecked_after_restart": True,
        "concurrent_clients": args.concurrency, "server_bind_ready_ms": round(startup * 1000, 2),
        "latency_ms": {"median": round(statistics.median(times), 2),
                       "p95": round(statistics.quantiles(times, n=20, method="inclusive")[18], 2)},
        "completed_runs_per_second": round(args.runs / elapsed, 2),
        "server_cpu_seconds": round((final_cpu - idle_cpu) / os.sysconf("SC_CLK_TCK"), 3),
        "server_rss_kib": {"before": idle_rss, "after": final_rss},
        "sqlite_wal_and_shm_growth_bytes": growth,
        "graceful_restart_verify_and_stop_ms": round(restart * 1000, 2),
        "provider_token_usage": None,
        "poll_interval_ms": 20,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=Path("target"))
    parser.add_argument("--build", choices=("debug", "release"), required=True)
    parser.add_argument("--runs", type=int, default=30)
    parser.add_argument("--concurrency", type=int, default=4)
    parser.add_argument("--nodes", type=int, default=20)
    args = parser.parse_args()
    if not 2 <= args.runs <= 2000 or not 1 <= args.concurrency <= 16 or not 2 <= args.nodes <= 100:
        parser.error("use 2–2000 runs, 1–16 concurrent clients, and 2–100 nodes")
    print(json.dumps(measure(args), indent=2))
