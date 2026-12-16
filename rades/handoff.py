"""Select one resumed RADES task from an attested GitHub checkpoint."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import subprocess
import time

from rades import ci_wait, ledger

REPOSITORY = "gasparcsneto/Reddington"
DIRECTIVE = 7720355441
OWNER = "gasparcsneto"
CHECKPOINT = Path("docs/rades/workflow-failure-handler-studio-state.json")
PLAN = Path("docs/rades/workflow-failure-handler-studio-plan.json")
LEDGER = Path(".rades/workflow-failure-handler-studio.sqlite")
WORKFLOW = "phase-0.yml"
WAIT_LEDGER = Path(".rades/ci-wait.sqlite")
BUDGET = 2
LEASE_SECONDS = 15 * 60


def query(*arguments, lines=False, payload=None):
    command = subprocess.run(["gh", *arguments, *(["--input", "-"] if payload is not None else [])],
                             check=True, capture_output=True, text=True, timeout=15,
                             input=None if payload is None else json.dumps(payload))
    if lines:
        return [json.loads(line) for line in command.stdout.splitlines()]
    return json.loads(command.stdout)


def checked_run(commit):
    runs = query("api", f"repos/{REPOSITORY}/actions/workflows/{WORKFLOW}/runs"
                        f"?event=pull_request&head_sha={commit}&per_page=1")["workflow_runs"]
    return ci_wait.classify(runs, commit)


def read_pr(pr):
    return query("api", f"repos/{REPOSITORY}/pulls/{pr}")


def head_matches(entry, head, branch):
    candidate = entry.get("head")
    return (entry.get("state") == "open" and entry.get("draft") is True
            and isinstance(candidate, dict) and candidate.get("sha") == head
            and candidate.get("ref") == branch)


def probe_ci(pr, head, branch):
    try:
        if not head_matches(read_pr(pr), head, branch):
            return ci_wait.Observation("head_changed")
        return checked_run(head)
    except subprocess.TimeoutExpired as error:
        raise ci_wait.TransientApiError() from error
    except subprocess.CalledProcessError as error:
        stderr = (error.stderr or "").lower()
        if re.search(r"http (408|429|5[0-9]{2})\b", stderr) or any(
            phrase in stderr for phrase in ("rate limit", "connection reset", "connection refused",
                                             "i/o timeout", "no such host", "temporary failure")
        ):
            raise ci_wait.TransientApiError() from error
        raise


ACTIVE_PRS_QUERY = """
query($owner:String!, $repository:String!, $endCursor:String) {
  repository(owner:$owner,name:$repository) {
    pullRequests(states:OPEN,first:100,after:$endCursor,orderBy:{field:CREATED_AT,direction:DESC}) {
      nodes { number }
      pageInfo { hasNextPage endCursor }
    }
  }
}
"""


def active_pr_numbers():
    owner, repository = REPOSITORY.split("/", 1)
    numbers = query("api", "graphql", "--paginate",
                    "-f", f"owner={owner}", "-f", f"repository={repository}",
                    "-f", f"query={ACTIVE_PRS_QUERY}",
                    "--jq", ".data.repository.pullRequests.nodes[].number", lines=True)
    if any(type(number) is not int or number <= 0 for number in numbers):
        raise ValueError("GitHub returned an invalid active pull request number")
    return list(dict.fromkeys(numbers))


def github(pr):
    entry = read_pr(pr)
    if (not isinstance(entry, dict) or entry.get("number") != pr
            or entry.get("state") != "open" or entry.get("draft") is not True):
        raise ValueError("No open draft matches the checkpoint")
    head = entry.get("head")
    if not isinstance(head, dict):
        raise ValueError("GitHub did not return a head for the draft")
    commit, branch = head.get("sha"), head.get("ref")
    if not isinstance(commit, str) or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("GitHub did not return a valid commit SHA")
    if not isinstance(branch, str) or not branch:
        raise ValueError("GitHub did not return a branch for the draft")
    authority = query("api", f"repos/{REPOSITORY}/issues/comments/{DIRECTIVE}")
    if (authority.get("id") != DIRECTIVE or authority.get("user", {}).get("login") != OWNER
            or authority.get("author_association") != "OWNER"
            or not authority.get("issue_url", "").endswith(f"/repos/{REPOSITORY}/issues/2")):
        raise ValueError("The GitHub owner directive could not be authenticated")
    observation = checked_run(commit)
    if observation.status != "success":
        raise ValueError(f"The candidate's latest PR CI is {observation.status}")
    active = active_pr_numbers()
    if pr not in active:
        raise ValueError("The checkpoint draft is absent from the active pull requests")
    return entry, observation.run, active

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


def claim_candidate(db, now):
    attempts = db.execute(
        "SELECT count(*) FROM event WHERE kind='start' AND timestamp>=?", (now - 86400,),
    ).fetchone()[0]
    if attempts >= BUDGET:
        raise ValueError("RADES has used its rolling 24-hour dispatch budget")
    return ledger.status(db)["next"]


def claim(db, now):
    if claim_candidate(db, now) is None:
        return None
    return ledger.claim(db, "First invocation from the verified GitHub handoff", LEASE_SECONDS, now)


CLAIM_SCHEMA = """
CREATE TABLE IF NOT EXISTS dispatch_intent (
    task TEXT PRIMARY KEY REFERENCES task(id),
    head TEXT NOT NULL,
    pr INTEGER NOT NULL,
    run INTEGER NOT NULL,
    nonce TEXT NOT NULL,
    marker TEXT
);
"""


def remote_receipt(task):
    path = f"repos/{REPOSITORY}/git/ref/heads/rades/claims/{task.lower()}"
    try:
        return query("api", path)["object"]["sha"]
    except subprocess.CalledProcessError as error:
        if "HTTP 404" in (error.stderr or ""):
            return None
        raise


def marker_commit(head, pr, run, task, nonce):
    tree = query("api", f"repos/{REPOSITORY}/git/commits/{head}")["tree"]["sha"]
    identity = {"name": "Reddington RADES", "email": "rades@reddington.invalid"}
    marker = query("api", "--method", "POST", f"repos/{REPOSITORY}/git/commits",
                   payload={"tree": tree, "parents": [head],
                            "message": f"RADES reservation {task}\n\nPR #{pr} · CI {run} · {nonce}",
                            "author": identity, "committer": identity})
    if (not re.fullmatch(r"[0-9a-f]{40}", marker["sha"])
            or marker["sha"] == head or marker["tree"]["sha"] != tree
            or [parent["sha"] for parent in marker["parents"]] != [head]
            or any(marker[role].get(field) != value
                   for role in ("author", "committer") for field, value in identity.items())):
        raise ValueError("GitHub did not confirm the immutable reservation marker")
    return marker["sha"]


def confirm_receipt(task, marker):
    found = remote_receipt(task)
    if found is None:
        try:
            reserve_github(task, marker)
            return
        except (subprocess.SubprocessError, ValueError):
            # The server may have created the ref before the response was lost.
            found = remote_receipt(task)
            if found is None:
                raise
    if found != marker:
        raise ValueError("A different executor already reserved this task on GitHub")


def durable_claim(db, plan, state, pr, head, run, *, clock=time.time):
    # Save the intent and then its unique marker before emitting the remote receipt.
    with db:
        db.execute("BEGIN IMMEDIATE")
        now = int(clock())
        reconcile(db, plan, state, now)
        next_task = claim_candidate(db, now)
        if next_task is None:
            return None
        task = next_task["id"]
        if not re.fullmatch(r"[A-Z0-9-]{1,64}", task):
            raise ValueError("Invalid task identifier for a GitHub receipt")
        db.execute("""
            INSERT INTO dispatch_intent(task,head,pr,run,nonce) VALUES(?,?,?,?,?)
            ON CONFLICT(task) DO NOTHING
        """, (task, head, pr, run, secrets.token_hex(16)))
        intent = db.execute("SELECT * FROM dispatch_intent WHERE task=?", (task,)).fetchone()
        if (intent["head"], intent["pr"]) != (head, pr):
            raise ValueError("Existing receipt intent belongs to a different candidate")
        if intent["marker"] is None and intent["run"] != run:
            # No marker was made durable, so no remote ref can have been emitted.
            db.execute("UPDATE dispatch_intent SET run=? WHERE task=?", (run, task))
            intent = db.execute("SELECT * FROM dispatch_intent WHERE task=?", (task,)).fetchone()

    marker = intent["marker"]
    if marker is None:
        candidate = marker_commit(head, pr, intent["run"], task, intent["nonce"])
        with db:
            db.execute("UPDATE dispatch_intent SET marker=? WHERE task=? AND marker IS NULL AND run=?",
                       (candidate, task, intent["run"]))
            marker = db.execute("SELECT marker FROM dispatch_intent WHERE task=?", (task,)).fetchone()[0]
            if marker is None:
                raise ValueError("Attestation run changed during reservation")

    confirm_receipt(task, marker)
    # Ref creation and SQLite cannot share a transaction. Recheck before granting the lease.
    if not head_matches(read_pr(pr), head, state["branch"]):
        raise ValueError("Draft head changed during reservation")
    observed = checked_run(head)
    if observed.status != "success" or observed.run != run:
        raise ValueError("Draft CI changed during reservation")
    with db:
        db.execute("BEGIN IMMEDIATE")
        now = int(clock())
        next_task = claim_candidate(db, now)
        if next_task is None or next_task["id"] != task:
            return None
        result = ledger.claim(db, "First invocation from the verified GitHub handoff", LEASE_SECONDS, now)
        ledger.record(db, task, "github_receipt", now, {"marker": marker, "pr": pr, "head": head, "run": run})
        return result


def connect(path):
    path.parent.mkdir(mode=0o700, exist_ok=True)
    db = sqlite3.connect(path, timeout=5)
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA foreign_keys=ON")
    return db


def local_head():
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    dirty = subprocess.check_output(["git", "status", "--porcelain"], text=True)
    if not re.fullmatch(r"[0-9a-f]{40}", head) or dirty:
        raise ValueError("Use a clean checkout at the exact attested draft head")
    return head


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pr", type=int, help="Open draft to attest via the GitHub CLI")
    parser.add_argument("--lane", choices=("primary", "icm"), default="primary",
                        help="Choose the existing primary queue or the independent ICM checkpoint")
    parser.add_argument("--claim", action="store_true", help="Claim one task on this registered runner")
    parser.add_argument("--wait-ci", type=int, metavar="SECONDS",
                        help="Resume persisted CI polling for up to 600 seconds (0 for a due poll only)")
    args = parser.parse_args()
    if (args.claim or args.wait_ci is not None) and args.pr is None:
        parser.error("--claim and --wait-ci require an authenticated draft PR")
    if args.wait_ci is not None and not 0 <= args.wait_ci <= 600:
        parser.error("--wait-ci must be between 0 and 600 seconds")
    checkpoint, plan_path, ledger_path = CHECKPOINT, PLAN, LEDGER
    if args.lane == "icm":
        checkpoint = Path("docs/rades/icm-local-model-qualification-state.json")
        plan_path = Path("docs/rades/icm-local-model-qualification-plan.json")
        ledger_path = Path(".rades/icm-local-model-qualification.sqlite")
    state = json.loads(checkpoint.read_text())
    plan = json.loads(plan_path.read_text())
    try:
        next_task = check_checkpoint(state, plan)
        result = {"next_task": next_task, "claimed": False}
        if args.pr is not None:
            local = local_head()
            os.umask(0o077)
            if args.wait_ci is not None:
                with closing(connect(WAIT_LEDGER)) as db:
                    db.executescript(ci_wait.SCHEMA)
                    observed = ci_wait.wait(db, args.pr, local,
                                            lambda: probe_ci(args.pr, local, state["branch"]),
                                            args.wait_ci)
                result.update(pr=args.pr, head=local, ci_wait=observed)
                if observed["status"] != "success":
                    print(json.dumps(result, ensure_ascii=False))
                    return
            pr, run, active = github(args.pr)
            if not head_matches(pr, local, state["branch"]) or local_head() != local:
                raise ValueError("Use a clean checkout at the exact attested draft head")
            result.update(pr=args.pr, active_prs=active, head=local, ci_run=run)
        if args.claim:
            with closing(connect(ledger_path)) as db:
                db.executescript(ledger.SCHEMA + CLAIM_SCHEMA)
                task = durable_claim(db, plan, state, args.pr, local, run)
            result.update(claimed=task is not None, task=task)
        print(json.dumps(result, ensure_ascii=False))
    except (ValueError, OSError, sqlite3.Error, subprocess.SubprocessError) as error:
        parser.exit(1, f"RADES handoff unavailable: {error}\n")


if __name__ == "__main__":
    main()
