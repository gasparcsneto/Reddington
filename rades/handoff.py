"""Select one resumed RADES task from an attested GitHub checkpoint."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import time

from rades import ledger

REPOSITORY = "gasparcsneto/Reddington"
DIRECTIVE = 7720355441
OWNER = "gasparcsneto"
CHECKPOINT = Path("docs/rades/studio-agent-delegation-state.json")
PLAN = Path("docs/rades/studio-agent-delegation-plan.json")
LEDGER = Path(".rades/studio-agent-delegation.sqlite")
WORKFLOW = "phase-0.yml"
BUDGET = 2
LEASE_SECONDS = 15 * 60


def query(*arguments, lines=False):
    command = subprocess.run(["gh", *arguments], check=True, capture_output=True,
                             text=True, timeout=15)
    if lines:
        return [json.loads(line) for line in command.stdout.splitlines()]
    return json.loads(command.stdout)


def github(pr):
    prs = query("api", "--paginate", f"repos/{REPOSITORY}/pulls?state=open&per_page=100",
                "--jq", ".[] | {number, isDraft: .draft, headRefOid: .head.sha, headRefName: .head.ref}",
                lines=True)
    entry = next((item for item in prs if item["number"] == pr), None)
    if entry is None or not entry["isDraft"]:
        raise ValueError("No open draft matches the checkpoint")
    commit = entry["headRefOid"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("GitHub did not return a valid commit SHA")
    authority = query("api", f"repos/{REPOSITORY}/issues/comments/{DIRECTIVE}")
    if (authority.get("id") != DIRECTIVE or authority.get("user", {}).get("login") != OWNER
            or authority.get("author_association") != "OWNER"
            or not authority.get("issue_url", "").endswith(f"/repos/{REPOSITORY}/issues/2")):
        raise ValueError("The GitHub owner directive could not be authenticated")
    runs = query("api", f"repos/{REPOSITORY}/actions/workflows/{WORKFLOW}/runs"
                        f"?event=pull_request&head_sha={commit}&per_page=1")["workflow_runs"]
    if not runs or runs[0]["head_sha"] != commit or runs[0]["conclusion"] != "success":
        raise ValueError("The candidate's latest PR CI is not successful")
    return entry, runs[0]["id"], [item["number"] for item in prs]


def check_checkpoint(state, plan):
    if state["plan_digest"] != ledger.digest(ledger.canonical(plan)):
        raise ValueError("The plan differs from the checkpoint")
    evidence = state["completed"]
    completed = set(evidence)
    tasks = {task["id"]: task for task in plan["tasks"]}
    blockers = state.get("environment_blockers", {})
    blocked = set(blockers)
    if (not completed <= tasks.keys() or
            any(not set(tasks[key]["after"]) <= completed for key in completed)):
        raise ValueError("Completed tasks must respect the dependency graph")
    if not blocked <= tasks.keys() or blocked & completed:
        raise ValueError("Blocked tasks must be known and incomplete")
    references = list(evidence.values()) + [item["evidence"] for item in blockers.values()]
    for reference in references:
        path = Path(reference)
        if (not path.is_relative_to("docs/phase-1") or not path.is_file()
                or not path.resolve().is_relative_to(Path("docs/phase-1").resolve())):
            raise ValueError("Checkpoint evidence must resolve to a tracked Phase 1 artifact")
    return next((item["id"] for item in sorted(plan["tasks"], key=lambda t: (t["priority"], t["id"]))
                 if item["id"] not in completed | blocked and set(item["after"]) <= completed), None)


def reconcile(db, plan, state, now):
    ledger.init(db, plan)
    # Rehydrate only published acceptance records, after HEAD and CI were verified.
    for task_id, evidence in state["completed"].items():
        task = db.execute("SELECT state FROM task WHERE id=?", (task_id,)).fetchone()
        if task["state"] == "running":
            raise ValueError("A local task is running. Reconcile its existing lease first.")
        if task["state"] == "pending":
            db.execute("UPDATE task SET state='done' WHERE id=?", (task_id,))
            ledger.record(db, task_id, "verified_checkpoint", now, {"evidence": evidence})
    for task_id, blocker in state.get("environment_blockers", {}).items():
        task = db.execute("SELECT state FROM task WHERE id=?", (task_id,)).fetchone()
        if task["state"] == "running":
            raise ValueError("A blocked task still has a local lease. Reconcile that lease first.")
        if task["state"] == "pending":
            db.execute("UPDATE task SET state='blocked' WHERE id=?", (task_id,))
            ledger.record(db, task_id, "environment_blocker", now, blocker)


def reserve_github(task, head):
    if not re.fullmatch(r"[A-Z0-9-]{1,64}", task):
        raise ValueError("Invalid task identifier for a GitHub receipt")
    ref = f"refs/heads/rades/claims/{task.lower()}"
    receipt = query("api", "--method", "POST", f"repos/{REPOSITORY}/git/refs",
                    "-f", f"ref={ref}", "-f", f"sha={head}")
    if receipt.get("ref") != ref or receipt.get("object", {}).get("sha") != head:
        raise ValueError("GitHub did not confirm creation of the dispatch receipt")


def claim(db, now, head=None):
    attempts = db.execute(
        "SELECT count(*) FROM event WHERE kind='start' AND timestamp>=?", (now - 86400,),
    ).fetchone()[0]
    if attempts >= BUDGET:
        raise ValueError("RADES has used its rolling 24-hour dispatch budget")
    next_task = ledger.status(db)["next"]
    if not next_task:
        return None
    task = ledger.claim(db, "First invocation from the verified GitHub handoff", LEASE_SECONDS, now)
    if head is not None:
        reserve_github(task["id"], head)
    return task


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pr", type=int, help="Open draft to attest via the GitHub CLI")
    parser.add_argument("--claim", action="store_true", help="Claim one task on this registered runner")
    args = parser.parse_args()
    if args.claim and args.pr is None:
        parser.error("--claim requires an authenticated draft PR")
    state = json.loads(CHECKPOINT.read_text())
    plan = json.loads(PLAN.read_text())
    try:
        next_task = check_checkpoint(state, plan)
        result = {"next_task": next_task, "claimed": False}
        if args.pr:
            pr, run, active = github(args.pr)
            local = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
            dirty = subprocess.check_output(["git", "status", "--porcelain"], text=True)
            if pr["headRefOid"] != local or pr["headRefName"] != state["branch"] or dirty:
                raise ValueError("Use a clean checkout at the exact attested draft head")
            result.update(pr=args.pr, active_prs=active, head=local, ci_run=run)
        if args.claim:
            os.umask(0o077)
            LEDGER.parent.mkdir(mode=0o700, exist_ok=True)
            with closing(sqlite3.connect(LEDGER)) as db:
                db.row_factory = sqlite3.Row
                db.execute("PRAGMA foreign_keys=ON")
                db.executescript(ledger.SCHEMA)
                with db:
                    db.execute("BEGIN IMMEDIATE")
                    now = int(time.time())
                    reconcile(db, plan, state, now)
                    task = claim(db, now, local)
            result.update(claimed=task is not None, task=task)
        print(json.dumps(result, ensure_ascii=False))
    except (ValueError, OSError, sqlite3.Error, subprocess.SubprocessError) as error:
        parser.exit(1, f"RADES handoff unavailable: {error}\n")


if __name__ == "__main__":
    main()
