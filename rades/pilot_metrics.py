"""Compare sanitized RADES pilot observations without booking work or tokens."""

import json
import re
import sys


MAX_INPUT_BYTES = 16 * 1024
MAX_MEASUREMENT = (1 << 63) - 1
WALL_TIMES = ("implementation_ms", "idle_ms", "ci_ms", "reconciliation_ms", "rework_ms")
COUNTERS = (
    "completed_features", "elapsed_ms", "model_calls", "conflicts", "duplicate_tasks",
    "failures", "regressions", "security_incidents", "cpu_ms", "peak_rss_bytes",
    *WALL_TIMES,
)
TOKEN_KINDS = ("provider_reported", "estimated")


def _count(value, field):
    if type(value) is not int or not 0 <= value <= MAX_MEASUREMENT:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def _token_observations(raw, model_calls):
    if not isinstance(raw, dict) or raw.keys() - set(TOKEN_KINDS):
        raise ValueError("Invalid token observations")
    observations = dict.fromkeys(TOKEN_KINDS)
    counted_calls = 0
    for kind, record in raw.items():
        keys = {"calls", "tokens"}
        if kind == "estimated":
            keys.add("method")
        if not isinstance(record, dict) or record.keys() != keys:
            raise ValueError("Invalid token observation")
        calls = _count(record["calls"], "token observation calls")
        tokens = _count(record["tokens"], "observed tokens")
        if not calls and tokens:
            raise ValueError("A token observation with no calls must have zero tokens")
        if kind == "estimated":
            method = record["method"]
            if not isinstance(method, str) or not re.fullmatch(r"[a-zA-Z0-9_.-]{1,64}", method):
                raise ValueError("Use a short identifier for the estimation method and version")
        observations[kind] = record.copy()
        counted_calls += calls
    if model_calls is not None and counted_calls > model_calls:
        raise ValueError("Token observations overlap or exceed total model calls")
    observations["unavailable_calls"] = None if model_calls is None else model_calls - counted_calls
    return observations


def _divide(value, divisor, scale=1):
    return value * scale / divisor if value is not None and divisor else None


def _batch(record, expected_mode):
    fields = {*COUNTERS, "mode", "workload_sha256", "tokens"}
    if not isinstance(record, dict) or record.keys() - fields:
        raise ValueError("Invalid batch fields")
    if record.get("mode") != expected_mode:
        raise ValueError(f"Expected the {expected_mode} batch")
    workload = record.get("workload_sha256")
    if not isinstance(workload, str) or not re.fullmatch(r"[0-9a-f]{64}", workload):
        raise ValueError("Use the SHA-256 of the workload equivalence manifest")

    report = {
        key: None if record.get(key) is None else _count(record[key], key)
        for key in COUNTERS
    }
    elapsed = report["elapsed_ms"]
    for phase in WALL_TIMES:
        if elapsed is not None and report[phase] is not None and report[phase] > elapsed:
            raise ValueError(f"{phase} exceeds batch elapsed time")

    calls = report["model_calls"]
    observations = _token_observations(record.get("tokens", {}), calls)
    complete = report["completed_features"]
    report.update(mode=expected_mode, workload_sha256=workload, tokens=observations)
    report["features_per_hour"] = _divide(complete, elapsed, 3_600_000)
    for kind, label in (("provider_reported", "measured"), ("estimated", "estimated")):
        observation = observations[kind]
        # An observation covering only some calls cannot explain the whole batch.
        tokens = observation["tokens"] if observation and observation["calls"] == calls else None
        report[f"{label}_tokens_per_feature"] = _divide(tokens, complete)
        report[f"features_per_million_{label}_tokens"] = _divide(complete, tokens, 1_000_000)
    return report


def compare(sequential, parallel):
    """Summarize a pair. Workload digests attest intended equivalence in the caller."""
    first = _batch(sequential, "sequential")
    second = _batch(parallel, "parallel")
    equivalent = first["workload_sha256"] == second["workload_sha256"]
    estimates = (first["tokens"]["estimated"], second["tokens"]["estimated"])
    same_estimator = all(estimates) and estimates[0]["method"] == estimates[1]["method"]
    ratios = {}
    for metric in (
        "features_per_hour", "features_per_million_measured_tokens",
        "features_per_million_estimated_tokens",
    ):
        comparable = equivalent and (metric != "features_per_million_estimated_tokens" or same_estimator)
        ratios[metric] = _divide(second[metric], first[metric]) if comparable else None
    missing = []
    if not equivalent:
        missing.append("workloads_differ")
    else:
        if ratios["features_per_hour"] is None:
            missing.append("throughput_not_comparable")
        if ratios["features_per_million_measured_tokens"] is None:
            missing.append("measured_token_efficiency_not_comparable")
    return {
        "status": "inconclusive" if missing else "comparable",
        "reasons": missing,
        "sequential": first,
        "parallel": second,
        "parallel_over_sequential": ratios,
    }


def recommend_concurrency(
    current, *, conflicts=0, duplicate_tasks=0, regressions=0, security_incidents=0,
    pending_candidates=0, infrastructure_saturated=False, token_budget_overrun=False,
):
    """Keep or reduce the initial cap. Advisory input never starts an executor."""
    if type(current) is not int or not 1 <= current <= 3:
        raise ValueError("The pilot cap must be between one and three")
    conflicts = _count(conflicts, "conflicts")
    duplicate_tasks = _count(duplicate_tasks, "duplicate tasks")
    regressions = _count(regressions, "regressions")
    security_incidents = _count(security_incidents, "security incidents")
    pending_candidates = _count(pending_candidates, "pending candidates")
    if any(type(flag) is not bool for flag in (infrastructure_saturated, token_budget_overrun)):
        raise ValueError("Resource signals must be booleans")
    signals = (
        ("conflicts", conflicts), ("duplicate_tasks", duplicate_tasks),
        ("regressions", regressions), ("security_incidents", security_incidents),
        ("integration_backlog", pending_candidates >= current),
        ("infrastructure_saturated", infrastructure_saturated),
        ("token_budget_overrun", token_budget_overrun),
    )
    reasons = [name for name, active in signals if active]
    return {"limit": max(1, current - 1) if reasons else current, "reasons": reasons}


def _unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("Duplicate field in pilot record")
    return fields


def main():
    try:
        raw = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
        if len(raw) > MAX_INPUT_BYTES:
            raise ValueError("Pilot record exceeds the input limit")
        pair = json.loads(raw, object_pairs_hook=_unique_fields)
        if not isinstance(pair, dict) or pair.keys() != {"sequential", "parallel"}:
            raise ValueError("Supply one sequential and one parallel batch")
        print(json.dumps(compare(pair["sequential"], pair["parallel"]), indent=2))
    except (ValueError, RecursionError) as error:
        print(str(error), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
