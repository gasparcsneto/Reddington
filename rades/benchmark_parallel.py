"""Measure the parallel ledger with equivalent synthetic waiting tasks."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import resource
from tempfile import TemporaryDirectory
import time

from rades import ledger, parallel


TASKS = 12
WAIT_MS = 80
WORKLOAD = {"tasks": TASKS, "simulated_wait_ms": WAIT_MS, "models": 0, "overlap": False}


def measure(workers):
    plan = {
        "objective": "Synthetic queue fixture",
        "mode": "parallel",
        "workers": workers,
        "tasks": [
            {
                "id": f"FIXTURE-{index:02}",
                "title": f"Wait on synthetic result {index}",
                "role": "fixture",
                "priority": index,
                "after": [],
                "paths": [f"fixtures/source-{index}"],
                "acceptance": "One recorded synthetic completion",
            }
            for index in range(TASKS)
        ],
    }
    with TemporaryDirectory(prefix="rades-parallel-bench-") as directory:
        root = Path(directory)
        database = root / "ledger.sqlite"
        parallel.initialize(database, plan)

        def executor(index):
            worker = f"fixture-{index}"
            completed = []
            for sequence in range(TASKS):
                receipt = root / f"{worker}-{sequence}.json"
                task = parallel.claim(database, worker, "Measure synthetic waiting workload", 30, receipt)
                if task is None:
                    break
                time.sleep(WAIT_MS / 1000)
                result = parallel.settle(database, receipt, "done", "Synthetic acceptance")
                completed.append(result["id"])
            return completed

        started = time.perf_counter_ns()
        cpu_start = time.process_time_ns()
        with ThreadPoolExecutor(max_workers=workers) as pool:
            finished = [task for completed in pool.map(executor, range(workers)) for task in completed]
        cpu_ms = (time.process_time_ns() - cpu_start) / 1e6
        wall_ms = (time.perf_counter_ns() - started) / 1e6
        if len(finished) != TASKS or len(set(finished)) != TASKS or any(
            task["state"] != "done" for task in parallel.status(database)["tasks"]
        ):
            raise RuntimeError("The fixture did not settle every synthetic task once")
    return {
        "fixture": WORKLOAD,
        "fixture_sha256": ledger.digest(ledger.canonical(WORKLOAD)),
        "workers": workers,
        "completed_synthetic_tasks": TASKS,
        "wall_ms": round(wall_ms, 2),
        "cpu_ms": round(cpu_ms, 2),
        "peak_rss_kib": resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
        "model_calls": 0,
        "product_completions_measured": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workers", type=int, choices=range(1, parallel.MAX_WORKERS + 1))
    args = parser.parse_args()
    print(json.dumps(measure(args.workers)))


if __name__ == "__main__":
    main()
