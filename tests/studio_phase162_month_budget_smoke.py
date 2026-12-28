"""Phase 162: a workspace's monthly limit that stops model calls.

A real server and a stand-in model. The stand-in is local, so its calls
cost nothing; what the month has spent is written into the spend ledger
directly (a provider that charges must be reached over https, which no
stand-in here can be). Everything else is the product's own path: the
budget is set through the API, runs are started through the API, and the
steps are handed out, or not, by the queue.
"""
import json
import sqlite3
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import STATS, Handler, call, chain, llm, provider, run_to_end, save, step

CHECKS = 0
CODE = "run_limit_month_budget"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def plain(node_id):
    return {"id": node_id, "kind": "set", "fields": {node_id: 1}}


def budget(base, workspace="default", status=200, **fields):
    return call(base, f"/api/workspaces/{workspace}/budget", method="PUT", status=status, payload=fields)


def costs(base, workspace="default"):
    return call(base, f"/api/analytics/costs?workspace_id={workspace}")


def ledger(database, statement, *values):
    with sqlite3.connect(database, timeout=20) as connection:
        return connection.execute(statement, values).fetchall()


def refused(base, workflow_id, node="ask"):
    """Runs the workflow and returns the run if `node` was stopped by the month's limit without a call."""
    before = STATS["calls"]
    run = run_to_end(base, workflow_id)
    check(run["state"] == "dead_letter" and step(run, node)["failure"] == CODE, run)
    check(STATS["calls"] == before, "a model was called past the limit")
    return run


def allowed(base, workflow_id):
    before = STATS["calls"]
    run = run_to_end(base, workflow_id)
    check(run["state"] == "succeeded" and STATS["calls"] == before + 1, run)
    return run


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase162.sqlite"
            with launch(test_binary(), database) as base:
                provider(base, "p162", f"http://127.0.0.1:{mock.server_address[1]}")
                call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
                save(base, chain("m-ask", [llm("ask", "p162")]))
                save(base, chain("m-plain", [plain("only")]))
                save(base, chain("m-mixed", [plain("before"), llm("ask", "p162"), plain("after")]))
                call(base, "/api/workflows?workspace_id=ops", method="POST", status=201,
                     payload={"workflow": chain("o-ask", [llm("ask", "p162")]), "expected_revision": None})

                # A budget as it was before: it reports, and stops nothing.
                saved = budget(base, monthly_limit_usd=1, warn_at_pct=80)
                check(saved["enforce"] is False and saved["monthly_limit_usd"] == 1, saved)
                first = allowed(base, "m-ask")
                # The month has spent its limit (written into the ledger: see the top of this file).
                ledger(database, "INSERT INTO run_model_spend(run_id,node_id,epoch,calls,prompt_tokens,completion_tokens,cost_usd,updated_ms)"
                                 " VALUES(?,?,?,?,?,?,?,?)", first["id"], "seeded", 99, 1, 10, 10, 1.0, int(time.time() * 1000))
                seen = costs(base)
                check(seen["budget"]["enforce"] is False and seen["budget_blocked"] is False
                      and abs(seen["month_metered_cost_usd"] - 1.0) < 1e-9, seen)
                # A budget that only reports keeps its status on the older estimate, as before.
                check(seen["budget_status"] == "ok" and seen["budget_used_pct"] == 0, seen)
                allowed(base, "m-ask")

                # The same budget, now set to stop model calls.
                saved = budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=True)
                check(saved["enforce"] is True, saved)
                seen = costs(base)
                check(seen["budget"]["enforce"] is True and seen["budget_blocked"] is True, seen)
                # With the stop on, the status and the bar follow the figure the limit is held against.
                check(seen["budget_status"] == "exceeded" and abs(seen["budget_used_pct"] - 100) < 1e-6, seen)
                stopped = refused(base, "m-ask")
                view = call(base, f"/api/runs/{stopped['id']}/limits")
                check(view["stopped_by"] == "month_budget", view)
                # It is a failed run like another: in the dead-letter queue, with the reason.
                held = [entry for entry in call(base, "/api/dlq?status=open&workspace_id=default")["entries"] if entry["run_id"] == stopped["id"]]
                check(len(held) == 1 and CODE in json.dumps(held[0]), held)
                # A step that calls no model still runs; in a mixed workflow the steps before the model step ran, none after.
                check(run_to_end(base, "m-plain")["state"] == "succeeded")
                mixed = refused(base, "m-mixed")
                states = {item["node_id"]: item["state"] for item in mixed["steps"]}
                check(states["before"] == "succeeded" and states["after"] != "succeeded", states)
                # Another workspace has its own month and its own budget.
                allowed(base, "o-ask")
                check(costs(base, "ops")["budget_blocked"] is False and costs(base, "ops")["month_metered_cost_usd"] == 0)

                # Raising the limit, or switching the stop off, lets calls through again; lowering it stops them again.
                budget(base, monthly_limit_usd=5, warn_at_pct=80, enforce=True)
                allowed(base, "m-ask")
                seen = costs(base)
                check(seen["budget_blocked"] is False and seen["budget_status"] == "ok" and abs(seen["budget_used_pct"] - 20) < 1e-6, seen)
                budget(base, monthly_limit_usd=1.2, warn_at_pct=80, enforce=True)
                check(costs(base)["budget_status"] == "warn" and costs(base)["budget_blocked"] is False, costs(base))
                budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=True)
                refused(base, "m-ask")
                budget(base, monthly_limit_usd=1, warn_at_pct=80)
                allowed(base, "m-ask")
                check(costs(base)["budget"]["enforce"] is False)
                # A limit of zero is no limit, enforced or not.
                budget(base, monthly_limit_usd=0, warn_at_pct=80, enforce=True)
                allowed(base, "m-ask")
                check(costs(base)["budget_blocked"] is False)

                # What a run of last month spent is not held against this month.
                budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=True)
                refused(base, "m-ask")
                ledger(database, "UPDATE runs SET created_ms = created_ms - ? WHERE id = ?", 40 * 86_400_000, first["id"])
                check(costs(base)["month_metered_cost_usd"] == 0 and costs(base)["budget_blocked"] is False, costs(base))
                allowed(base, "m-ask")

                # The switch is a yes or a no, and the change is in the audit log.
                budget(base, status=422, monthly_limit_usd=1, warn_at_pct=80, enforce="yes")
                events = call(base, "/api/audit?entity_type=budget&limit=1")["events"]
                check(events[0]["metadata_json"]["enforce"] is True and events[0]["metadata_json"]["monthly_limit_usd"] == 1, events)
            version, = ledger(database, "PRAGMA user_version")[0]
            check(version == 72, version)
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase162_month_budget": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
