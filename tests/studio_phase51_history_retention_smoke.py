"""Opt-in history retention against a real server: nothing is removed unless
a keep time is set; with one set, old chat threads, traces and audit events
leave on the janitor's timer while the server is idle; pinned threads and
open dead-letter entries stay; every pass is in the audit log with numbers
only; a bad keep time stops the start."""

import json
import os
import sqlite3
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase32_api_smoke import call

DAY_MS = 86_400_000
COVERED = ("chat_sessions", "chat_messages", "run_agent_steps", "trigger_events", "notifications",
           "channel_messages", "dlq_entries", "arena_runs", "eval_runs", "workflow_test_runs", "audit_events")
RUNS = iter(range(1000, 2000))


def seed(database, tag, stamp, pinned=0, dlq="dismissed"):
    """One row in every covered table, stamped `stamp`, each carrying the text PRIVATE-<tag>."""
    run = next(RUNS)
    connection = sqlite3.connect(database)
    with connection:
        connection.executescript(f"""
            INSERT INTO chat_sessions(id,workspace_id,title,mode,pinned,created_at,updated_at)
              VALUES('cs-{tag}','default','Thread {tag}','direct_model',{pinned},{stamp},{stamp});
            INSERT INTO chat_messages(id,session_id,role,content,created_at)
              VALUES('cm-{tag}','cs-{tag}','user','PRIVATE-{tag}',{stamp});
            INSERT INTO run_agent_steps(id,workspace_id,run_id,node_id,node_kind,step_index,step_type,actor_name,
                input_summary_json,output_summary_json,duration_ms,status,created_at)
              VALUES('as-{tag}','default',{run},'{tag}','agent',0,'thought','a','{{}}','{{"note":"PRIVATE-{tag}"}}',0,'ok',{stamp});
            INSERT INTO trigger_events(id,registration_id,workspace_id,trigger_type,status,payload_preview,created_at)
              VALUES('te-{tag}','r','default','webhook','succeeded','PRIVATE-{tag}',{stamp});
            INSERT INTO notifications(id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,
                status,payload_json,created_at)
              VALUES('no-{tag}','default',{run},'n','in_app','t','PRIVATE-{tag}','info','live','delivered','{{}}',{stamp});
            INSERT INTO channel_messages(gateway_id,direction,peer,text,status,created_ms,updated_ms)
              VALUES('g','in','p','PRIVATE-{tag}','received',{stamp},{stamp});
            INSERT INTO dlq_entries(id,workspace_id,workflow_id,workflow_name,run_id,source,error_message,
                input_payload_json,node_outputs_json,status,created_at,updated_at)
              VALUES('dl-{tag}','default','w','W',{run},'manual','e','{{"q":"PRIVATE-{tag}"}}','{{}}','{dlq}',{stamp},{stamp});
            INSERT INTO arena_runs(id,workspace_id,prompt,candidates_json,results_json,created_at)
              VALUES('ar-{tag}','default','PRIVATE-{tag}','[]','[]',{stamp});
            INSERT INTO eval_runs(id,suite_id,workspace_id,status,summary_json,results_json,created_at)
              VALUES('ev-{tag}','s','default','completed','{{}}','[]',{stamp});
            INSERT INTO workflow_test_runs(id,workspace_id,workflow_id,total,passed,failed,duration_ms,results_json,created_at)
              VALUES('wt-{tag}','default','w',0,0,0,0,'[]',{stamp});
            INSERT INTO audit_events(id,workspace_id,entity_type,entity_id,entity_name,action,summary,metadata_json,
                created_at,actor,actor_role)
              VALUES('au-{tag}','default','workflow','w','W','update','seeded {tag}','{{}}',{stamp},'system','system');
        """)
    connection.close()


def counts(database):
    connection = sqlite3.connect(database)
    try:
        return {table: connection.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] for table in COVERED}
    finally:
        connection.close()


def ids(database, table, column="id"):
    connection = sqlite3.connect(database)
    try:
        return sorted(str(row[0]) for row in connection.execute(f"SELECT {column} FROM {table}"))
    finally:
        connection.close()


def in_files(database, needle):
    """Whether the text is anywhere in the live database files (main file, log, shared memory)."""
    return any(needle.encode() in path.read_bytes() for path in Path(database).parent.glob(Path(database).name + "*"))


def protection(base):
    return call(base, "/api/system/health")["protection"]


def bad_keep_times_stop_the_start(binary, tmp):
    for name, value in (("REDDINGTON_RETAIN_CHAT_DAYS", "0"), ("REDDINGTON_RETAIN_TRACE_DAYS", "forever"),
                        ("REDDINGTON_RETAIN_AUDIT_DAYS", "-7"), ("REDDINGTON_RETAIN_AUDIT_DAYS", "")):
        result = subprocess.run(
            [str(binary)], capture_output=True, text=True, timeout=30,
            env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "refused.sqlite"), name: value})
        assert result.returncode != 0 and name in result.stderr, (name, value, result.returncode, result.stderr[-300:])


def main():
    binary = test_binary()
    report = {}
    saved = {name: os.environ.pop(name, None) for name in
             ("REDDINGTON_RETAIN_CHAT_DAYS", "REDDINGTON_RETAIN_TRACE_DAYS", "REDDINGTON_RETAIN_AUDIT_DAYS", "REDDINGTON_JANITOR_SECS")}
    os.environ["REDDINGTON_JANITOR_SECS"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase51.sqlite"
            # A first start creates the schema, and one audited action gives the log a real entry.
            with launch(binary, database) as base:
                call(base, "/api/variables", method="POST", status=201,
                     payload={"id": "phase51-var", "key": "PHASE51_NOTE", "value": "plain", "description": "plain variable"})
            now = int(time.time() * 1000)
            assert all(stamp > 10**12 for stamp in
                       (row[0] for row in sqlite3.connect(database).execute("SELECT created_at FROM audit_events"))), \
                "history timestamps are expected in milliseconds"
            seed(database, "old", now - 40 * DAY_MS)
            seed(database, "pinned", now - 40 * DAY_MS, pinned=1, dlq="open")
            seed(database, "new", now - DAY_MS)
            seeded = counts(database)

            # The default: no keep time. Three janitor passes later everything is still there.
            with launch(binary, database) as base:
                passes = protection(base)["counters"]["janitor_passes"]
                deadline = time.monotonic() + 10
                while protection(base)["counters"]["janitor_passes"] < passes + 3:
                    assert time.monotonic() < deadline, "the janitor is not running"
                    time.sleep(0.2)
                state = protection(base)
                assert state["retention"] == {"chat_days": None, "trace_days": None, "audit_days": None, "run_days": None, "run_count": None}, state["retention"]
                assert state["counters"]["history_rows_purged"] == 0, state["counters"]
            assert counts(database) == seeded, (counts(database), seeded)
            assert in_files(database, "PRIVATE-old")

            # Keep times set. The server is left alone: no request is sent until the old rows are gone.
            os.environ.update(REDDINGTON_RETAIN_CHAT_DAYS="30", REDDINGTON_RETAIN_TRACE_DAYS="30",
                              REDDINGTON_RETAIN_AUDIT_DAYS="30")
            with launch(binary, database) as base:
                started = time.monotonic()
                while "cs-old" in ids(database, "chat_sessions") or "au-old" in ids(database, "audit_events"):
                    assert time.monotonic() - started < 10, ("history was not removed while idle", counts(database))
                    time.sleep(0.1)
                report["idle_cleanup_s"] = round(time.monotonic() - started, 2)

                # Old rows are gone; recent ones, the pinned thread and the open dead-letter entry stay.
                assert ids(database, "chat_sessions") == ["cs-new", "cs-pinned"]
                assert ids(database, "chat_messages") == ["cm-new", "cm-pinned"]
                assert ids(database, "dlq_entries") == ["dl-new", "dl-pinned"]
                for table, prefix in (("run_agent_steps", "as"), ("trigger_events", "te"), ("notifications", "no"),
                                      ("arena_runs", "ar"), ("eval_runs", "ev"), ("workflow_test_runs", "wt")):
                    assert ids(database, table) == [f"{prefix}-new"], (table, ids(database, table))
                assert ids(database, "channel_messages", "text") == ["PRIVATE-new"]
                # The log is emptied right after the removal is committed: a short wait, then it must be gone.
                gone_by = time.monotonic() + 2
                while in_files(database, "PRIVATE-old") and time.monotonic() < gone_by:
                    time.sleep(0.05)
                assert not in_files(database, "PRIVATE-old"), "removed text is still in the live database files"
                assert in_files(database, "PRIVATE-new") and in_files(database, "PRIVATE-pinned")

                # The Studio agrees, and the pass is in the audit log: numbers and policy, no content.
                threads = {session["id"] for session in call(base, "/api/chat/sessions")["sessions"]}
                assert threads == {"cs-new", "cs-pinned"}, threads
                audit = call(base, "/api/audit?limit=100")["events"]
                passes = [event for event in audit if event["entity_id"] == "history-retention"]
                assert len(passes) == 1, passes
                entry = passes[0]
                metadata = json.loads(entry["metadata_json"]) if isinstance(entry.get("metadata_json"), str) else entry["metadata_json"]
                removed = metadata["removed"]
                # Two of each trace table (old and pinned-tagged), one closed dead-letter entry,
                # one unpinned thread, and the two old seeded audit events.
                assert removed["chat_sessions"] == 1 and removed["chat_messages"] == 1 and removed["dlq_entries"] == 1, removed
                assert removed["run_agent_steps"] == 2 and removed["channel_messages"] == 2, removed
                assert removed["audit_events"] == 2, removed
                assert metadata["policy"] == {"chat_days": 30, "trace_days": 30, "audit_days": 30, "run_days": None, "run_count": None}, metadata
                assert entry["actor"] == "system" and entry["action"] == "delete", entry
                assert "PRIVATE" not in json.dumps(audit)
                # The entry made before any keep time was set is recent, and is still there.
                assert any(event["entity_type"] == "variable" for event in audit), audit

                state = protection(base)
                assert state["retention"] == {"chat_days": 30, "trace_days": 30, "audit_days": 30, "run_days": None, "run_count": None}, state["retention"]
                total = sum(removed.values())
                assert state["counters"]["history_rows_purged"] >= total, (state["counters"], total)
                assert state["counters"]["janitor_failures"] == 0, state["counters"]
                assert "PRIVATE" not in json.dumps(state)
                report["rows_removed"] = total

                # Later passes find nothing more and write nothing more.
                time.sleep(2.5)
                again = [event for event in call(base, "/api/audit?limit=100")["events"]
                         if event["entity_id"] == "history-retention"]
                assert len(again) == 1, again

            for name in ("REDDINGTON_RETAIN_CHAT_DAYS", "REDDINGTON_RETAIN_TRACE_DAYS", "REDDINGTON_RETAIN_AUDIT_DAYS"):
                os.environ.pop(name, None)
            bad_keep_times_stop_the_start(binary, tmp)
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print("phase 51 history retention smoke: ok", json.dumps(report))


if __name__ == "__main__":
    main()
