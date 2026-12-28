"""Phase 162: a workspace's monthly limit that stops model calls.

A real server and a stand-in model. The stand-in is local, so its calls
cost nothing; what the month has spent is written into the spend ledger
directly, as the product writes it: the step's spend, and the same sum
added to the month it was written in (a provider that charges must be
reached over https, which no stand-in here can be). The product's own
writing of both, over the end of a month, is in the Rust tests.
Everything else is the product's own path: the
budget is set through the API, runs are started through the API, and the
steps are handed out, or not, by the queue.
"""
import json
import sqlite3
import sys
import threading
import time
from datetime import datetime, timezone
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


def month_start(at_ms):
    day = datetime.fromtimestamp(at_ms / 1000, tz=timezone.utc)
    return int(datetime(day.year, day.month, 1, tzinfo=timezone.utc).timestamp() * 1000)


def spend(database, run_id, usd, workspace="default", node="seeded"):
    """A step of `run_id` whose model calls cost `usd`, written now."""
    now = int(time.time() * 1000)
    with sqlite3.connect(database, timeout=20) as connection:
        connection.execute(
            "INSERT INTO run_model_spend(run_id,node_id,epoch,calls,prompt_tokens,completion_tokens,cost_usd,updated_ms,workspace_id)"
            " VALUES(?,?,?,?,?,?,?,?,?)", (run_id, node, 99, 1, 10, 10, usd, now, workspace))
        connection.execute(
            "INSERT INTO workspace_month_spend(workspace_id,month_start_ms,cost_usd,updated_ms) VALUES(?,?,?,?)"
            " ON CONFLICT(workspace_id,month_start_ms) DO UPDATE SET cost_usd=cost_usd+excluded.cost_usd, updated_ms=excluded.updated_ms",
            (workspace, month_start(now), usd, now))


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
                # Until here only the local stand-in was called: no month was charged anything.
                check(ledger(database, "SELECT COALESCE(SUM(cost_usd),0), COUNT(*) FROM workspace_month_spend") == [(0, 0)])
                spend(database, first["id"], 1.0)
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
                # A caller that knows only the limit and the warning (the Studio before this switch,
                # a script) changes those and leaves the stop as it was: it cannot turn it off unawares.
                kept = budget(base, monthly_limit_usd=1, warn_at_pct=70)
                check(kept["enforce"] is True and kept["warn_at_pct"] == 70, kept)
                check(budget(base, monthly_limit_usd=1)["enforce"] is True)
                check(budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=None)["enforce"] is True)
                check(ledger(database, "SELECT enforce FROM workspace_budgets WHERE workspace_id='default'")[0][0] == 1)
                refused(base, "m-ask")
                # Only an explicit false turns it off, and left out after that it stays off.
                check(budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=False)["enforce"] is False)
                allowed(base, "m-ask")
                check(budget(base, monthly_limit_usd=1, warn_at_pct=80)["enforce"] is False)
                check(costs(base)["budget"]["enforce"] is False)
                # A workspace's first budget stops nothing unless asked to.
                check(budget(base, "ops", monthly_limit_usd=9)["enforce"] is False)
                call(base, "/api/workspaces/ops/budget", method="PUT", payload={"monthly_limit_usd": 0, "warn_at_pct": 80, "enforce": False})
                # A limit of zero is no limit, enforced or not.
                budget(base, monthly_limit_usd=0, warn_at_pct=80, enforce=True)
                allowed(base, "m-ask")
                check(costs(base)["budget_blocked"] is False)

                # A month is the one a spend was written in, whenever its run began. A run that began
                # last month and spent this month is held against this month.
                budget(base, monthly_limit_usd=1, warn_at_pct=80, enforce=True)
                refused(base, "m-ask")
                ledger(database, "UPDATE runs SET created_ms = created_ms - ? WHERE id = ?", 40 * 86_400_000, first["id"])
                seen = costs(base)
                check(abs(seen["month_metered_cost_usd"] - 1.0) < 1e-9 and seen["budget_blocked"] is True, seen)
                refused(base, "m-ask")
                # What was spent last month is not: the same sum written in the month before holds nothing now.
                this_month = month_start(int(time.time() * 1000))
                ledger(database, "UPDATE workspace_month_spend SET month_start_ms=? WHERE workspace_id='default' AND month_start_ms=?",
                       month_start(this_month - 1), this_month)
                check(costs(base)["month_metered_cost_usd"] == 0 and costs(base)["budget_blocked"] is False, costs(base))
                allowed(base, "m-ask")

                # What a workflow spent stays with the workspace it was spent in. (No call of the API
                # that I found moves a saved workflow to another workspace; the store can, so the move
                # is made in the ledger, as the store makes it.)
                spent = ledger(database, "SELECT DISTINCT workspace_id FROM run_model_spend WHERE node_id='ask' AND run_id IN"
                                         " (SELECT id FROM runs WHERE workflow_id='m-ask')")
                check(spent == [("default",)], spent)
                spent = ledger(database, "SELECT DISTINCT workspace_id FROM run_model_spend WHERE run_id IN"
                                         " (SELECT id FROM runs WHERE workflow_id='o-ask')")
                check(spent == [("ops",)], spent)
                last = allowed(base, "m-ask")
                spend(database, last["id"], 1.5)
                refused(base, "m-mixed")
                ledger(database, "UPDATE workflows SET workspace_id='ops' WHERE id='m-ask'")
                # The workspace it left is as spent as before, and still stops its other workflows.
                seen = costs(base)
                check(abs(seen["month_metered_cost_usd"] - 1.5) < 1e-9 and seen["budget_blocked"] is True, seen)
                refused(base, "m-mixed")
                # The workspace it arrived in was handed none of it, and holds it by its own limit only.
                check(costs(base, "ops")["month_metered_cost_usd"] == 0, costs(base, "ops"))
                allowed(base, "m-ask")
                budget(base, "ops", monthly_limit_usd=1, warn_at_pct=80, enforce=True)
                allowed(base, "m-ask")
                # Back where it was, it meets the limit it left.
                ledger(database, "UPDATE workflows SET workspace_id='default' WHERE id='m-ask'")
                refused(base, "m-ask")
                check(abs(costs(base)["month_metered_cost_usd"] - 1.5) < 1e-9 and costs(base, "ops")["month_metered_cost_usd"] == 0)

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
