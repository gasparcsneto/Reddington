"""Compare the synthetic MCP crash scenario using the selected debug binary."""

import argparse
import json
import math
from pathlib import Path
import resource
from statistics import fmean
from tempfile import TemporaryDirectory
import time

from studio_phase201_mcp_effect_receipt_smoke import exercise


def percentile(values, fraction):
    return sorted(values)[math.ceil(len(values) * fraction) - 1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--runs", type=int, default=20)
    args = parser.parse_args()
    if not 1 <= args.runs <= 100:
        parser.error("expect between 1 and 100 runs")
    started = time.monotonic()
    cases = []
    for _ in range(args.runs):
        with TemporaryDirectory() as folder:
            cases.append(exercise(Path(folder) / "bench.sqlite", args.baseline))
    elapsed = time.monotonic() - started
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    latencies = [row["recovery_ms"] for row in cases]
    summary = {
        "baseline": args.baseline,
        "runs": args.runs,
        "settled": len(cases),
        "unexpected_duplicate_scenarios": sum(row["effect_dispatches"] > 1 for row in cases),
        "succeeded_scenarios": sum(row["state"] == "succeeded" for row in cases),
        "operator_reconciliation_scenarios": sum(row["state"] == "dead_letter" for row in cases),
        "model_calls": sum(row["model_calls"] for row in cases),
        "input_tokens": None,
        "output_tokens": None,
        "model_message_input_bytes": sum(row["input_bytes"] for row in cases),
        "model_message_output_bytes": sum(row["output_bytes"] for row in cases),
        "recovery_ms": {
            "mean": round(fmean(latencies), 1),
            "p95": percentile(latencies, .95),
            "p99": percentile(latencies, .99),
        },
        "server_cpu_seconds": round(usage.ru_utime + usage.ru_stime, 3),
        "server_peak_rss_kib_linux": usage.ru_maxrss,
        "scenarios_per_second_sequential": round(args.runs / elapsed, 3),
    }
    print(json.dumps(summary, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
