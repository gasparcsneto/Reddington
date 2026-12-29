"""Phase 184: how many runs a workspace may start in a calendar month.

Through the real server: runs by hand, from a webhook, from a schedule, as
replays and as sub-workflows; what is counted, what the limit refuses, and
that a refused run did nothing. `--browser` sets the limit in the Studio.
"""
import json
import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary
from studio_phase157_one_shot_schedule_smoke import register, shown, tick
from studio_phase162_month_budget_smoke import ledger, month_start, plain
from studio_phase182_respond_file_smoke import publish, respond, workflow as answering, hook
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save, step
from studio_phase82_run_up_to_node_smoke import alert
from studio_phase86_checkpoint_resume_smoke import flow, resume, stopped

CHECKS = 0
CODE = "run_limit_month_runs"
DATABASE = None


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def limit(base, runs=None, workspace="default", status=200, **fields):
    payload = {"monthly_limit_usd": 0, **fields}
    if runs is not None:
        payload["monthly_run_limit"] = runs
    return call(base, f"/api/workspaces/{workspace}/budget", method="PUT", status=status, payload=payload)


def costs(base, workspace="default"):
    return call(base, f"/api/analytics/costs?workspace_id={workspace}")


def count(base, workspace="default"):
    seen = costs(base, workspace)
    return seen["month_runs"], seen["month_runs_refused"]


def close(base):
    """Sets the limit to what the month has started: the next run is refused."""
    limit(base, count(base)[0])
    check(costs(base)["runs_blocked"] is True)


def did_nothing(run):
    check(run["state"] == "dead_letter" and [item["failure"] for item in run["steps"] if item.get("failure")] == [CODE], run)
    check(all(item["attempt"] == 0 and not item.get("output") for item in run["steps"]), run)


def newest(base, workflow_id):
    run, = ledger(DATABASE, "SELECT MAX(id) FROM runs WHERE workflow_id=?", workflow_id)[0]
    return call(base, f"/api/runs/{run}")


def kept_runs():
    return ledger(DATABASE, "SELECT COUNT(*) FROM runs")[0][0]


def by_hand(base):
    save(base, chain("m-plain", [plain("only")]))
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
    call(base, "/api/workflows?workspace_id=ops", method="POST", status=201,
         payload={"workflow": chain("o-plain", [plain("only")]), "expected_revision": None})
    # Counted from the start, limit or not.
    check(limit(base)["monthly_run_limit"] == 0 and count(base) == (0, 0))
    check(run_to_end(base, "m-plain")["state"] == "succeeded" and count(base) == (1, 0))
    check(costs(base)["runs_blocked"] is False, "no limit was set")
    check(limit(base, 2)["monthly_run_limit"] == 2 and costs(base)["runs_blocked"] is False)
    check(run_to_end(base, "m-plain")["state"] == "succeeded" and count(base) == (2, 0))
    seen = costs(base)
    # The number of runs and the spend are two limits: one says nothing of the other.
    check(seen["runs_blocked"] is True and seen["budget_blocked"] is False and seen["budget_status"] == "ok", seen)
    refused = run_to_end(base, "m-plain")
    did_nothing(refused)
    check(count(base) == (2, 1))
    check(call(base, f"/api/runs/{refused['id']}/limits")["stopped_by"] == "month_runs")
    held = [entry for entry in call(base, "/api/dlq?status=open&workspace_id=default")["entries"] if entry["run_id"] == refused["id"]]
    check(len(held) == 1 and CODE in json.dumps(held[0]), held)
    # Another workspace has its own month.
    check(run_to_end(base, "o-plain")["state"] == "succeeded" and count(base, "ops") == (1, 0) and count(base) == (2, 1))
    # And its own limit, which holds nobody else.
    limit(base, 1, "ops")
    did_nothing(run_to_end(base, "o-plain"))
    check(count(base, "ops") == (1, 1) and costs(base, "ops")["runs_blocked"] is True)
    limit(base, 0, "ops")
    check(run_to_end(base, "o-plain")["state"] == "succeeded" and count(base, "ops") == (2, 1))
    # A save that does not name the limit keeps it; a replay is a run like another.
    check(limit(base, warn_at_pct=70)["monthly_run_limit"] == 2)
    again = call(base, f"/api/runs/{refused['id']}/replay", method="POST", status=202, payload={})
    did_nothing(call(base, f"/api/runs/{again['run_id']}"))
    limit(base, 3)
    again = call(base, f"/api/dlq/{held[0]['id']}/replay", method="POST", payload={})
    check(again["state"] == "succeeded" and count(base) == (3, 2), (again, count(base)))
    # Outside what a limit may be.
    for wrong in (-1, 1.5, "3", 1_000_000_001):
        refusal = call(base, "/api/workspaces/default/budget", method="PUT", status=400 if wrong == 1_000_000_001 else 422,
                       payload={"monthly_limit_usd": 0, "monthly_run_limit": wrong})
        check("monthly_run_limit" in json.dumps(refusal), refusal)
    check(costs(base)["budget"]["monthly_run_limit"] == 3)
    events = call(base, "/api/audit?entity_type=budget&limit=1")["events"]
    check(events[0]["metadata_json"]["monthly_run_limit"] == 3, events)
    limit(base, 0)


def at_the_same_time(base):
    """Runs asked for at once share what is left: no more than that start."""
    started, refused = count(base)
    limit(base, started + 4)
    with ThreadPoolExecutor(max_workers=8) as pool:
        states = sorted(run["state"] for run in pool.map(lambda _: run_to_end(base, "m-plain"), range(12)))
    check(states == ["dead_letter"] * 8 + ["succeeded"] * 4, states)
    check(count(base) == (started + 4, refused + 8))
    limit(base, 0)


def a_child_is_part_of_its_parent(base):
    save(base, chain("m-parent", [{"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "m-plain", "max_depth": 2}}]))
    started, refused = count(base)
    runs = kept_runs()
    # The last run of the month may still call its sub-workflow.
    limit(base, started + 1)
    parent = run_to_end(base, "m-parent")
    check(parent["state"] == "succeeded" and kept_runs() == runs + 2, parent)
    check(count(base) == (started + 1, refused))
    did_nothing(run_to_end(base, "m-parent"))
    check(kept_runs() == runs + 3)
    limit(base, 0)


def nobody_is_asked(base):
    """A run that waits for a person asks nobody when it may not start."""
    gated = {**chain("m-gated", [alert("tell", "Somebody")]), "schema_version": max_schema()}
    gated["nodes"][1]["permission_mode"] = "manual"
    save(base, gated)

    def pending():
        return len(call(base, "/api/approvals?state=pending"))

    before = pending()
    close(base)
    did_nothing(run_to_end(base, "m-gated"))
    check(pending() == before)
    limit(base, 0)
    # Let through, the same run does wait for one.
    waiting = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": "m-gated", "input": {}})["run_id"]
    deadline = time.time() + 20
    while pending() == before and time.time() < deadline:
        time.sleep(0.05)
    check(pending() == before + 1, call(base, f"/api/runs/{waiting}"))
    call(base, f"/api/runs/{waiting}/cancel", method="POST", payload={})


def from_a_webhook(base):
    trigger = publish(base, answering("m-hook", [respond(value_path=["order"], status_code=202)]))
    check(hook(base, "m-hook", {"order": {"n": 1}})["status"] == 202)
    started, refused = count(base)
    close(base)
    before = time.time()
    answer = hook(base, "m-hook", {"order": {"n": 2}})
    # The caller is told at once that the run failed, not left until the wait ends.
    check(answer["status"] >= 500 and time.time() - before < 10, answer)
    did_nothing(newest(base, "m-hook"))
    check(count(base) == (started, refused + 1))
    limit(base, 0)
    check(hook(base, "m-hook", {"order": {"n": 3}})["status"] == 202)
    check(shown(base, trigger)["enabled"] is True)


def from_a_schedule(base):
    registration, _ = register(base, "*/5 * * * *", "m-clock")
    started, refused = count(base)
    close(base)
    due = shown(base, registration)["next_run_at"]
    # Told a time ahead: the count is that of the month the tick's clock says.
    ahead = month_start(due) != month_start(int(time.time() * 1000))
    tick(base, due)
    if not ahead:
        did_nothing(newest(base, "m-clock"))
        check(count(base) == (started, refused + 1))
    # The schedule goes on: it is set to its next time, and runs once it may.
    following = shown(base, registration)["next_run_at"]
    check(following == due + 300_000, (due, following))
    limit(base, 0)
    tick(base, following)
    run = newest(base, "m-clock")
    deadline = time.time() + 20
    while run["state"] not in ("succeeded", "dead_letter") and time.time() < deadline:
        time.sleep(0.05)
        run = call(base, f"/api/runs/{run['id']}")
    check(run["state"] == "succeeded", run)


def from_an_app_and_a_routine(base):
    call(base, "/api/workflows/m-plain/publish", method="POST", status=201, payload={"slug": "m-plain", "title": "Plain", "mode": "form"})
    routine = call(base, "/api/routines", method="POST", status=201, payload={
        "id": "m-routine", "name": "Routine", "workflow_id": "m-clock", "permission_mode": "full_access",
        "enabled": True, "input": {}, "trigger": {"trigger_type": "schedule", "schedule": "@every 1h"}})
    started, refused = count(base)
    close(base)
    request = Request(base + "/api/run/m-plain", b"{}", {"Content-Type": "application/json"}, method="POST")
    with urlopen(request, timeout=30) as response:
        answer = response.status, response.read().decode()
    # Whoever uses an app is told that the run failed, not whose limit it was.
    body = json.loads(answer[1])
    check(answer[0] == 200 and body["ok"] is False and body["status"] == "dead_letter" and "limit" not in answer[1], answer)
    did_nothing(newest(base, "m-plain"))
    call(base, f"/api/routines/{routine['id']}/run", method="POST", payload={})
    did_nothing(newest(base, "m-clock"))
    check(count(base) == (started, refused + 2), count(base))
    limit(base, 0)


def from_a_checkpoint(base):
    """Going on from a checkpoint starts a run: refused before there is one."""
    save(base, flow("m-check", manual=False))
    _, checkpoint = stopped(base, "m-check")
    close(base)
    runs, before = kept_runs(), count(base)
    refusal = resume(base, checkpoint, status=409)
    check("monthly limit" in refusal["message"], refusal)
    check(kept_runs() == runs and count(base) == before)
    limit(base, 0)
    resume(base, checkpoint)
    check(count(base) == (before[0] + 1, before[1]))


def in_the_studio(base):
    started, refused = count(base)
    environment = {**os.environ, "REDDINGTON_RUNS": json.dumps({"base": base, "started": started, "refused": refused, "shot": os.environ.get("REDDINGTON_SHOT")})}
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase184_month_runs.cjs")], check=True, env=environment, timeout=120)
    check(costs(base)["budget"]["monthly_run_limit"] == started and costs(base)["runs_blocked"] is True)


def main():
    global DATABASE
    os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
    with TemporaryDirectory() as folder:
        database = DATABASE = Path(folder) / "phase184.sqlite"
        with launch(test_binary(), database) as base:
            by_hand(base)
            if "--browser" in sys.argv:
                in_the_studio(base)
                print(json.dumps({"studio_phase184_month_runs": "passed in a browser", "checks": CHECKS}))
                return
            at_the_same_time(base)
            a_child_is_part_of_its_parent(base)
            nobody_is_asked(base)
            from_a_webhook(base)
            from_a_schedule(base)
            from_an_app_and_a_routine(base)
            from_a_checkpoint(base)
            limit(base, 5)
            before = count(base)
        # Kept over a restart, and a run that is gone gives nothing back.
        ledger(database, "DELETE FROM runs WHERE workflow_id='m-plain'")
        with launch(test_binary(), database) as base:
            check(count(base) == before and costs(base)["runs_blocked"] is True, (count(base), before))
            # Only this month's count is held against the limit.
            now = month_start(int(time.time() * 1000))
            ledger(database, "UPDATE workspace_month_runs SET month_start_ms=? WHERE workspace_id='default' AND month_start_ms=?",
                   month_start(now - 1), now)
            check(count(base) == (0, 0) and costs(base)["runs_blocked"] is False)
            check(run_to_end(base, "m-clock")["state"] == "succeeded")
        check(ledger(database, "PRAGMA user_version") == [(72,)])
    print(json.dumps({"studio_phase184_month_runs": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    main()
