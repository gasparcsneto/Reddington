"""Compare a preserved Studio candidate chain without checking it out or reserving tasks."""

import argparse
from contextlib import closing
import json
from pathlib import Path
import re
import sqlite3
import subprocess

from rades import ci_wait, ledger

SHA = re.compile(r"[a-f0-9]{40}\Z")
PHASE = re.compile(r"Phase (\d+)-R:")
EVENTS = ("push", "pull_request")
TASK_ID = re.compile(r"RADES-COMP-[A-Z0-9-]{1,52}\Z")


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def changed(before, after):
    return set(filter(None, git("diff", "--no-renames", "--name-only", "-z", before, after).split("\0")))


def inventory(base, destination, tip, first_phase, last_phase):
    for sha in (base, destination, tip):
        if not SHA.fullmatch(sha) or git("cat-file", "-t", sha).strip() != "commit":
            raise ValueError("use exact and locally available commit SHAs")
    if first_phase < 1 or first_phase > last_phase:
        raise ValueError("invalid phase interval")
    if git("merge-base", destination, tip).strip() != base:
        raise ValueError("the preserved base differs from the current merge base")
    commits = git("rev-list", "--reverse", "--first-parent", f"{base}..{tip}").splitlines()
    if len(commits) != last_phase - first_phase + 1:
        raise ValueError("chain length does not match the expected interval")

    divergent = changed(base, destination)
    patch_status = {sha: sign for sign, sha in
                    (line.split() for line in git("cherry", destination, tip, base).splitlines())}
    phases, parent = [], base
    for number, sha in zip(range(first_phase, last_phase + 1), commits, strict=True):
        parents, subject = git("show", "-s", "--format=%P%n%s", sha).splitlines()
        match = PHASE.match(subject)
        if parents != parent or not match or int(match.group(1)) != number:
            raise ValueError("phase order or single-parent ancestry differs from the handoff")
        files = changed(parent, sha)
        phases.append({
            "phase": number,
            "sha": sha,
            "parent": parent,
            "patch_status": {
                "-": "equivalent_patch", "+": "different_patch", None: "already_reachable",
            }[patch_status.get(sha)],
            "paths": sorted(files),
            "paths_changed_in_destination": sorted(files & divergent),
        })
        parent = sha
    left, right = map(int, git("rev-list", "--left-right", "--count", f"{destination}...{tip}").split())
    return {
        "base": base, "destination": destination, "tip": tip,
        "destination_only_commits": left, "candidate_only_commits": right,
        "destination_paths_changed_since_base": len(divergent), "phases": phases,
    }


def exact_ci(runs, head, workflow_id):
    if not SHA.fullmatch(head) or type(workflow_id) is not int or workflow_id <= 0:
        raise ValueError("use an exact head SHA and workflow ID")
    observations = {}
    for event in EVENTS:
        latest_key = (0, 0)
        latest_runs = []
        for run in runs:
            if (run["workflow_id"], run["head_sha"], run["event"]) != (workflow_id, head, event):
                continue
            run_id = run["id"]
            attempt = run.get("run_attempt", 1)
            if type(run_id) is not int or run_id <= 0:
                raise ValueError("invalid run ID")
            if type(attempt) is not int or attempt <= 0:
                raise ValueError("invalid run attempt")
            key = (run_id, attempt)
            if key > latest_key:
                latest_key = key
                latest_runs = [run]
            elif key == latest_key:
                latest_runs.append(run)
        if latest_runs:
            snapshots = {ci_wait.classify([run], head) for run in latest_runs}
            if len(snapshots) == 1:
                observation = snapshots.pop()
            else:
                observation = ci_wait.Observation("conflicting_snapshots", latest_key[0])
        else:
            observation = ci_wait.Observation("missing")
        observations[event] = {
            "status": observation.status,
            "run": observation.run,
            "attempt": latest_key[1] or None,
            "conclusion": observation.conclusion,
        }
    return {
        "head": head, "workflow_id": workflow_id, "events": observations,
        "both_passed": all(value["status"] == "success" for value in observations.values()),
    }


def handoff(path, plan):
    """Project the complementary ledger without exporting notes or lease credentials."""
    ledger.validate_plan(plan)
    ids = {task["id"] for task in plan["tasks"]}
    if not ids or not all(TASK_ID.fullmatch(task_id) for task_id in ids):
        raise ValueError("expected a complementary plan")
    uri = path.resolve(strict=True).as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db, db:
        db.row_factory = sqlite3.Row
        db.execute("BEGIN")
        status = ledger.status(db, include_events=False)
    if status["objective"]["digest"] != ledger.digest(ledger.canonical(plan)):
        raise ValueError("ledger does not belong to the supplied plan")
    if {task["id"] for task in status["tasks"]} != ids:
        raise ValueError("ledger tasks differ from the supplied plan")
    fields = ("id", "state", "after", "attempts", "lease_until")
    return {
        "plan_digest": status["objective"]["digest"],
        "tasks": [{field: task[field] for field in fields} for task in status["tasks"]],
        "next_task": status["next"]["id"] if status["next"] else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    graph = sub.add_parser("inventory")
    for field in ("base", "destination", "tip"):
        graph.add_argument(field)
    graph.add_argument("first_phase", type=int)
    graph.add_argument("last_phase", type=int)
    ci = sub.add_parser("ci")
    ci.add_argument("head")
    ci.add_argument("workflow_id", type=int)
    ci.add_argument("runs", type=Path)
    state = sub.add_parser("handoff")
    state.add_argument("ledger", type=Path)
    state.add_argument("plan", type=Path)
    args = parser.parse_args()
    if args.action == "inventory":
        report = inventory(args.base, args.destination, args.tip, args.first_phase, args.last_phase)
    elif args.action == "ci":
        report = exact_ci(json.loads(args.runs.read_bytes()), args.head, args.workflow_id)
    else:
        report = handoff(args.ledger, json.loads(args.plan.read_bytes()))
    print(json.dumps(report, indent=2, ensure_ascii=False, sort_keys=True))


if __name__ == "__main__":
    main()
