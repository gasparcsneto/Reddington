"""`reddington doctor` says whether an installation is in order.

It runs without a server, from the environment and the database the server
would start with: the settings a start refuses, the database file and its
layout, and the Studio's own self-check on it. Each check is fine, a
warning, failed or skipped, with what to do; only a failure makes the exit
code 1. The same list of checks on the database is what `POST
/api/system/self-check` answers, with a level and a fix for each.
"""
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase175_wait_resume_smoke import call, send
from studio_phase31_api_smoke import failing_workflow

CHECKS = 0
LAYOUT = 72
ON_THE_DATABASE = ["database_read", "database_write", "database_integrity", "database_capacity", "starter_templates", "node_registry",
                   "helper_scripts", "model_providers", "credential_profiles", "dead_letters"]
BEFORE_IT = ["listen_address", "members", "worker_settings", "sandbox_settings", "harness_settings",
             "session_isolation", "limit_settings", "database_file"]
SETTINGS = ("REDDINGTON_ADDR", "REDDINGTON_AUTH_FILE", "REDDINGTON_WORKER", "REDDINGTON_WORKERS",
            "REDDINGTON_SANDBOX_REQUIRE", "REDDINGTON_HARNESS_REQUIRE", "REDDINGTON_STREAM_QUEUE_EVENTS",
            "REDDINGTON_DATA_DIR", "REDDINGTON_CONTAINER")


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def doctor(binary, database, *flags, code=0, **environment):
    """One run of the command: `(stdout, stderr)`, with the exit code checked."""
    clean = {name: value for name, value in os.environ.items() if name not in SETTINGS}
    done = subprocess.run([str(binary), "doctor", *flags], capture_output=True, text=True, timeout=60,
                          env={**clean, "REDDINGTON_DB": str(database), **environment})
    assert done.returncode == code, (flags, environment, done.returncode, done.stdout, done.stderr)
    return done.stdout, done.stderr


def report(binary, database, code=0, **environment):
    out, _ = doctor(binary, database, "--json", code=code, **environment)
    found = json.loads(out)
    check(found["ok"] is (code == 0), found)
    levels = [item["level"] for item in found["checks"]]
    check((found["failed"], found["warnings"], found["skipped"])
          == (levels.count("failed"), levels.count("warning"), levels.count("skipped")), found)
    check(all(item["ok"] is (item["level"] != "failed") for item in found["checks"]), found)
    return found


def by_name(found):
    names = [item["name"] for item in found["checks"]]
    check(len(names) == len(set(names)), names)
    return {item["name"]: item for item in found["checks"]}


def files(folder):
    return {path.name: path.read_bytes() for path in sorted(Path(folder).iterdir()) if path.is_file()}


def a_database_that_is_not_there(binary, tmp):
    folder = Path(tmp) / "none"
    folder.mkdir()
    database = folder / "studio.sqlite"
    found = report(binary, database)
    checks = by_name(found)
    check(list(checks) == BEFORE_IT + ["studio_self_check"], list(checks))
    check(checks["database_file"]["level"] == "warning" and "there is no database at" in checks["database_file"]["detail"])
    check("start the server once" in checks["database_file"]["fix"])
    check(checks["studio_self_check"]["level"] == "skipped")
    # Whether this process can keep a session apart depends on who runs the
    # smoke: as root it can, and as anyone else that check is a warning too.
    check(checks["session_isolation"]["level"] in ("ok", "warning"), checks["session_isolation"])
    apart = int(checks["session_isolation"]["level"] == "warning")
    check(("fix" in checks["session_isolation"]) is bool(apart), checks["session_isolation"])
    check((found["failed"], found["warnings"], found["skipped"]) == (0, 1 + apart, 1), found)
    # Nothing was created: a doctor looks, it does not set up.
    check(list(folder.iterdir()) == [], list(folder.iterdir()))
    # As lines: one per check, the fix under its check, the count last.
    out, err = doctor(binary, database)
    lines = out.splitlines()
    check(err == "" and len(lines) == len(checks) + 2 + apart, out)
    check(lines[0].startswith("ok       listen_address ") and "127.0.0.1:3217; nothing answers there now" in lines[0], lines[0])
    check(lines[-4].startswith("WARNING  database_file ") and lines[-3].strip().startswith("fix: start the server once"), lines)
    check(lines[-2].startswith("skipped  studio_self_check "), lines)
    check(lines[-1] == f"{len(checks)} checks: {len(checks) - 2 - apart} ok, {1 + apart} warnings, 0 failed, 1 skipped",
          lines[-1])
    check(list(folder.iterdir()) == [])


def a_report_that_looks_like_it_holds_a_secret_is_not_shown(binary, tmp):
    """The path of the database is part of the report: one shaped like a secret stops the report whole."""
    folder = Path(tmp) / ("api_" + "key=" + "held-back")
    folder.mkdir()
    database = folder / "studio.sqlite"
    for flags in ((), ("--json",)):
        out, err = doctor(binary, database, *flags, code=1)
        check(out == "" and err == "the report held what looks like a secret and is not shown\n", (flags, out, err))
    check(list(folder.iterdir()) == [])


def the_wrong_way_of_calling_it(binary, tmp):
    database = Path(tmp) / "usage.sqlite"
    for flags in (("--yaml",), ("--json", "--json"), ("json",), ("--json", "more")):
        out, err = doctor(binary, database, *flags, code=64)
        check(out == "" and err.strip() == "usage: reddington doctor [--json]", (flags, out, err))
    check(not database.exists())


def beside_a_server(binary, tmp):
    """The database of a running server, and what the server itself answers."""
    database = Path(tmp) / "live.sqlite"
    with launch(binary, database) as base:
        address = base.removeprefix("http://")
        found = report(binary, database, REDDINGTON_ADDR=address)
        checks = by_name(found)
        check(list(checks) == BEFORE_IT + ON_THE_DATABASE, list(checks))
        check(checks["listen_address"]["detail"] == f"{address}; something answers there now (a server is running)",
              checks["listen_address"])
        check(checks["database_file"]["level"] == "ok" and checks["database_file"]["detail"].endswith(f"layout {LAYOUT}"),
              checks["database_file"])
        for name in ("members", "worker_settings", "sandbox_settings", "harness_settings", "limit_settings",
                     "database_read", "database_write", "database_integrity", "starter_templates", "node_registry",
                     "helper_scripts", "credential_profiles", "dead_letters"):
            check(checks[name]["level"] == "ok" and "fix" not in checks[name], checks[name])
        check(checks["session_isolation"]["level"] in ("ok", "warning"), checks["session_isolation"])
        check(checks["dead_letters"]["detail"] == "no failed run waits in the dead-letter queue")
        check(checks["credential_profiles"]["detail"] == "0 credential profiles, every variable they name is set")
        check(found["failed"] == 0 and found["skipped"] == int(checks["database_capacity"]["level"] == "skipped"), found)
        # The scratch table of the write check is gone, and the layout is as it was.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("SELECT COUNT(*) FROM sqlite_master WHERE name='reddington_self_check'").fetchone()[0] == 0)
            check(connection.execute("PRAGMA user_version").fetchone()[0] == LAYOUT)

        # The Studio's own self-check is the same list on the database, each with its level.
        own = call(base, "/api/system/self-check", method="POST", payload={})
        check([item["name"] for item in own["checks"]] == ON_THE_DATABASE, own)
        check(own["ok"] is True and all(item["level"] in ("ok", "warning") or
                                       item["name"] == "database_capacity" and item["level"] == "skipped"
                                       for item in own["checks"]), own)
        check(all(set(item) <= {"name", "ok", "level", "detail", "fix", "duration_ms"} for item in own["checks"]), own)
        check(all(("fix" in item) is (item["level"] == "warning") for item in own["checks"]), own)

        # A provider whose key variable is not set, a profile whose variable is not set, a run that failed.
        call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": "p178-keyed", "name": "Keyed", "kind": "openai_compatible", "classification": "standard",
            "locality": "cloud", "model_id": "stand-in", "base_url": "https://models.invalid/v1",
            "api_key_env": "P178_MODEL_KEY", "enabled": True})
        # A provider that is switched off is not asked for its key.
        call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": "p178-off", "name": "Off", "kind": "openai_compatible", "classification": "standard",
            "locality": "cloud", "model_id": "stand-in", "base_url": "https://models.invalid/v1",
            "api_key_env": "P178_OFF_KEY", "enabled": False})
        call(base, "/api/credentials", method="POST", status=201, payload={
            "id": "p178-profile", "name": "Profile", "kind": "bearer_token", "env_var_name": "P178_PROFILE_TOKEN"})
        call(base, "/api/workflows", method="POST", status=201,
             payload={"workflow": failing_workflow("p178-fail"), "expected_revision": None})
        run_id = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": "p178-fail", "input": {}})["run_id"]
        began = time.monotonic()
        while call(base, f"/api/runs/{run_id}")["state"] != "dead_letter":
            check(time.monotonic() - began < 40, "the run did not fail")
            time.sleep(0.1)
        began = time.monotonic()
        while call(base, "/api/dlq?status=open")["open"] < 1:
            check(time.monotonic() - began < 20, "the failed run did not reach the dead-letter queue")
            time.sleep(0.1)

        found = report(binary, database, REDDINGTON_ADDR=address)
        checks = by_name(found)
        keyed = checks["model_providers"]
        check(keyed["level"] == "warning" and keyed["detail"]
              == "1 of 2 enabled providers name a key variable that is not set here: p178-keyed (P178_MODEL_KEY)", keyed)
        check(keyed["fix"] == "set the variable in the environment the server starts with, and start it again", keyed)
        profile = checks["credential_profiles"]
        check(profile["level"] == "warning" and profile["detail"]
              == "1 variables named by credential profiles are not set here: p178-profile (P178_PROFILE_TOKEN)", profile)
        dead = checks["dead_letters"]
        check(dead["level"] == "warning" and dead["detail"] == "1 failed runs wait in the dead-letter queue", dead)
        check(dead["fix"] == "open Explorer > DLQ: replay them or dismiss them", dead)
        check(found["ok"] is True and found["failed"] == 0 and found["warnings"] >= 3, found)
        # The server, started without those variables, says the same.
        own = {item["name"]: item for item in call(base, "/api/system/self-check", method="POST", payload={})["checks"]}
        for name in ("model_providers", "credential_profiles", "dead_letters"):
            check(own[name]["level"] == "warning" and own[name]["ok"] is True
                  and own[name]["detail"] == checks[name]["detail"] and own[name]["fix"] == checks[name]["fix"], own[name])

        # With the variables set where the doctor runs, those two are fine, and what they hold is never shown.
        model_key = "p178-" + "model-key-" + "0123456789abcdef"
        token = "p178-" + "profile-token-" + "fedcba9876543210"
        for flags in (("--json",), ()):
            out, err = doctor(binary, database, *flags, REDDINGTON_ADDR=address,
                              P178_MODEL_KEY=model_key, P178_PROFILE_TOKEN=token)
            check(model_key not in out + err and token not in out + err)
            check("P178_MODEL_KEY" not in out and "P178_PROFILE_TOKEN" not in out, out)
        set_now = by_name(report(binary, database, REDDINGTON_ADDR=address, P178_MODEL_KEY=model_key, P178_PROFILE_TOKEN=token))
        check(set_now["model_providers"]["level"] == "ok" and set_now["model_providers"]["detail"]
              == "2 of 3 providers enabled, every key variable they name is set", set_now["model_providers"])
        check(set_now["credential_profiles"]["detail"] == "1 credential profiles, every variable they name is set")
        # An empty variable is not a set one.
        empty = by_name(report(binary, database, REDDINGTON_ADDR=address, P178_MODEL_KEY="", P178_PROFILE_TOKEN=token))
        check(empty["model_providers"]["level"] == "warning", empty["model_providers"])

        # A failed run that was dismissed no longer waits.
        entry = call(base, "/api/dlq?status=open")["entries"][0]
        call(base, f"/api/dlq/{entry['id']}/dismiss", method="POST", payload={})
        dismissed = by_name(report(binary, database, REDDINGTON_ADDR=address))["dead_letters"]
        check(dismissed["level"] == "ok" and dismissed["detail"] == "no failed run waits in the dead-letter queue", dismissed)

        # The server went on working beside all of it.
        call(base, "/api/workflows", method="POST", status=201, payload={"workflow": {
            "schema_version": 26, "id": "p178-fine", "name": "Fine", "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                      {"id": "keep", "kind": "set", "fields": {"kept": True}}],
            "edges": [{"from": "start", "from_port": "main", "to": "keep", "to_port": "main"}]}, "expected_revision": None})
        fine = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": "p178-fine", "input": {}})["run_id"]
        began = time.monotonic()
        while call(base, f"/api/runs/{fine}")["state"] != "succeeded":
            check(time.monotonic() - began < 30, "the server stopped carrying out runs")
            time.sleep(0.05)
    # With the server stopped, nothing answers at its address.
    stopped = by_name(report(binary, database, REDDINGTON_ADDR=address))
    check(stopped["listen_address"]["detail"] == f"{address}; nothing answers there now (no server is running)",
          stopped["listen_address"])
    return database


TAKEN = ("the database already holds something named reddington_self_check, which the write check uses for its "
         "scratch table; it was left as it is and no write was tried")


def the_write_check_beside_another(binary, tmp):
    """The doctor command and the Studio check the same database at the same moment, and neither meets the other's table."""
    database = Path(tmp) / "at-once.sqlite"
    with launch(binary, database) as base:
        address = base.removeprefix("http://")
        clean = {name: value for name, value in os.environ.items() if name not in SETTINGS}
        environment = {**clean, "REDDINGTON_DB": str(database), "REDDINGTON_ADDR": address}
        own = []

        def asked():
            for _ in range(8):
                own.append(call(base, "/api/system/self-check", method="POST", payload={}))

        studio = [threading.Thread(target=asked) for _ in range(3)]
        for thread in studio:
            thread.start()
        told = []
        for _ in range(3):
            doctors = [subprocess.Popen([str(binary), "doctor", "--json"], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                        text=True, env=environment) for _ in range(4)]
            told += [(process.communicate(timeout=120), process.returncode) for process in doctors]
        for thread in studio:
            thread.join(timeout=120)
        check(len(told) == 12 and len(own) == 24, (len(told), len(own)))
        for (out, err), code in told:
            check(code == 0 and err == "", (code, err, out[-400:]))
            write = by_name(json.loads(out))["database_write"]
            check(write["level"] == "ok" and write["detail"] == "sqlite write round-trip succeeded", write)
        for answer in own:
            write = next(item for item in answer["checks"] if item["name"] == "database_write")
            check(write["level"] == "ok" and write["detail"] == "sqlite write round-trip succeeded", write)
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("SELECT COUNT(*) FROM sqlite_master WHERE name='reddington_self_check'").fetchone()[0] == 0)

        # Something of the owner's under the check's name: neither the command nor the Studio touches it.
        with closing(sqlite3.connect(database, timeout=10)) as connection:
            connection.executescript("CREATE TABLE Reddington_Self_Check (note TEXT NOT NULL, kept INTEGER);"
                                     "INSERT INTO Reddington_Self_Check VALUES ('mine', 1), ('also mine', 2);")
            connection.commit()

        def held():
            with closing(sqlite3.connect(database, timeout=10)) as connection:
                return (connection.execute("SELECT sql FROM sqlite_master WHERE name='Reddington_Self_Check'").fetchall(),
                        connection.execute("SELECT * FROM Reddington_Self_Check ORDER BY kept").fetchall())

        before = held()
        check(before[1] == [("mine", 1), ("also mine", 2)], before)
        found = report(binary, database, code=1, REDDINGTON_ADDR=address)
        write = by_name(found)["database_write"]
        check(write["level"] == "failed" and write["detail"] == TAKEN, write)
        check("rename it or take it away" in write["fix"], write)
        check(found["failed"] == 1, found)
        answer = call(base, "/api/system/self-check", method="POST", payload={})
        write = next(item for item in answer["checks"] if item["name"] == "database_write")
        check(answer["ok"] is False and write["level"] == "failed" and write["detail"] == TAKEN, answer)
        check(held() == before, held())
        # The server goes on: the other checks were made, and a workflow is still read.
        check(all(item["level"] != "failed" for item in answer["checks"] if item["name"] != "database_write"), answer)
        check(call(base, "/api/workflows") is not None)
        # Taken away by its owner, the check passes again.
        with closing(sqlite3.connect(database, timeout=10)) as connection:
            connection.execute("DROP TABLE Reddington_Self_Check")
            connection.commit()
        check(by_name(report(binary, database, REDDINGTON_ADDR=address))["database_write"]["level"] == "ok")
        check(call(base, "/api/system/self-check", method="POST", payload={})["ok"] is True)


def settings_that_stop_a_start(binary, tmp, database):
    """Each wrong setting is told, all in one run; the server stops at the first."""
    members = Path(tmp) / "members.json"
    members.write_text("this is not a members file")
    members.chmod(0o600)
    wrong = {
        "REDDINGTON_ADDR": "nowhere",
        "REDDINGTON_AUTH_FILE": str(members),
        "REDDINGTON_WORKER": "sometimes",
        "REDDINGTON_SANDBOX_REQUIRE": "strongest",
        "REDDINGTON_HARNESS_REQUIRE": "strongest",
        "REDDINGTON_STREAM_QUEUE_EVENTS": "many",
    }
    found = report(binary, database, code=1, **wrong)
    checks = by_name(found)
    failed = [name for name, item in checks.items() if item["level"] == "failed"]
    check(failed == ["listen_address", "members", "worker_settings", "sandbox_settings", "harness_settings", "limit_settings"],
          (failed, found))
    check(checks["listen_address"]["detail"] == "REDDINGTON_ADDR is not an address and a port")
    check(checks["members"]["detail"].startswith("the members file is not read: "), checks["members"])
    check(checks["worker_settings"]["detail"] == "REDDINGTON_WORKER must be local or external")
    for name, variable in (("sandbox_settings", "REDDINGTON_SANDBOX_REQUIRE"), ("harness_settings", "REDDINGTON_HARNESS_REQUIRE"),
                           ("limit_settings", "REDDINGTON_STREAM_QUEUE_EVENTS")):
        check(variable in checks[name]["detail"], checks[name])
        check("the server does not start while it is wrong" in checks[name]["fix"], checks[name])
    # Isolation is not asked while the settings it is set against are not read.
    check("session_isolation" not in checks, list(checks))
    # The database is looked at all the same.
    check(checks["database_file"]["level"] == "ok" and checks["database_integrity"]["level"] == "ok", found)
    check(found["failed"] == 6, found)
    out, _ = doctor(binary, database, code=1, **wrong)
    check(out.count("\nFAILED ") + out.startswith("FAILED ") == 6 and out.rstrip().endswith("6 failed, 0 skipped"), out)

    # One at a time: the doctor names it, and the server does not start with it.
    clean = {name: value for name, value in os.environ.items() if name not in SETTINGS}
    for variable, value, name in (
        ("REDDINGTON_WORKERS", "99", "worker_settings"),
        ("REDDINGTON_WORKERS", "none", "worker_settings"),
        ("REDDINGTON_STREAM_QUEUE_EVENTS", "many", "limit_settings"),
        ("REDDINGTON_SANDBOX_REQUIRE", "strongest", "sandbox_settings"),
        ("REDDINGTON_ADDR", "0.0.0.0:3299", "listen_address"),
        ("REDDINGTON_ADDR", "127.0.0.1", "listen_address"),
    ):
        one = by_name(report(binary, database, code=1, **{variable: value}))
        check([key for key, item in one.items() if item["level"] == "failed"] == [name], (variable, value, one))
        started = subprocess.run([str(binary)], capture_output=True, text=True, timeout=30,
                                 env={**clean, "REDDINGTON_DB": str(database), "REDDINGTON_ADDR": "127.0.0.1:0", variable: value})
        check(started.returncode != 0 and "Reddington http://" not in started.stdout, (variable, value, started.stdout, started.stderr))
    # Workers in other processes, and every interface inside a container: a warning, not a failure.
    external = by_name(report(binary, database, REDDINGTON_WORKER="external"))
    check(external["worker_settings"]["level"] == "warning" and "reddington worker" in external["worker_settings"]["fix"],
          external["worker_settings"])
    open_wide = by_name(report(binary, database, REDDINGTON_ADDR="0.0.0.0:3299", REDDINGTON_CONTAINER="1"))
    check(open_wide["listen_address"]["level"] == "ok" and open_wide["members"]["level"] == "warning"
          and "without sign-in" in open_wide["members"]["detail"], open_wide)
    counted = by_name(report(binary, database, REDDINGTON_WORKERS="4"))
    check(counted["worker_settings"]["detail"] == "the server carries out runs itself, 4 at a time")


def a_database_of_another_layout(binary, tmp, database):
    for layout, code, level, said in ((LAYOUT - 1, 0, "warning", "The server brings it up to date when it starts"),
                                      (LAYOUT + 1, 1, "failed", "it was written by a newer Reddington")):
        folder = Path(tmp) / f"layout-{layout}"
        folder.mkdir()
        other = folder / "studio.sqlite"
        with closing(sqlite3.connect(database)) as source, closing(sqlite3.connect(other)) as copy:
            source.backup(copy)
            copy.execute(f"PRAGMA user_version={layout}")
            copy.commit()
        before = files(folder)
        found = report(binary, other, code=code)
        checks = by_name(found)
        check(checks["database_file"]["level"] == level and said in checks["database_file"]["detail"]
              and f"has layout {layout}" in checks["database_file"]["detail"], checks["database_file"])
        check(checks["studio_self_check"]["level"] == "skipped" and not set(ON_THE_DATABASE) & set(checks), list(checks))
        # Not opened for writing: the database file is byte for byte what it was and still of
        # its own layout. Beside it only SQLite's own companions of a read may appear.
        after = files(folder)
        check(after["studio.sqlite"] == before["studio.sqlite"])
        check(set(after) <= {"studio.sqlite", "studio.sqlite-shm", "studio.sqlite-wal"}, sorted(after))
        with closing(sqlite3.connect(other)) as kept:
            check(kept.execute("PRAGMA user_version").fetchone()[0] == layout)
        if level == "warning":
            check("reddington backup" in checks["database_file"]["fix"])
    folder = Path(tmp) / "text"
    folder.mkdir()
    other = folder / "studio.sqlite"
    other.write_text("a line of text, not a database\n" * 60)
    before = files(folder)
    checks = by_name(report(binary, other, code=1))
    check(checks["database_file"]["level"] == "failed" and "cannot be read as a database" in checks["database_file"]["detail"],
          checks["database_file"])
    check(checks["studio_self_check"]["level"] == "skipped" and files(folder) == before)
    # A damaged database: SQLite's own look at the file says so.
    folder = Path(tmp) / "damaged"
    folder.mkdir()
    other = folder / "studio.sqlite"
    with closing(sqlite3.connect(database)) as source, closing(sqlite3.connect(other)) as copy:
        source.backup(copy)
        copy.execute("PRAGMA journal_mode=DELETE")
        copy.commit()
        page = copy.execute("PRAGMA page_size").fetchone()[0]
        root = copy.execute("SELECT rootpage FROM sqlite_master WHERE name='audit_events'").fetchone()[0]
    data = bytearray(other.read_bytes())
    start = (root - 1) * page
    data[start:start + page] = b"\x07" * page
    other.write_bytes(bytes(data))
    found = report(binary, other, code=1)
    told = [item for item in found["checks"] if item["level"] == "failed"]
    check(told and all(item["name"] in ("database_open", "database_read", "database_write", "database_integrity") for item in told), found)
    check(all("fix" in item for item in told), told)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        a_database_that_is_not_there(binary, tmp)
        the_wrong_way_of_calling_it(binary, tmp)
        a_report_that_looks_like_it_holds_a_secret_is_not_shown(binary, tmp)
        database = beside_a_server(binary, tmp)
        the_write_check_beside_another(binary, tmp)
        settings_that_stop_a_start(binary, tmp, database)
        a_database_of_another_layout(binary, tmp, database)
    print(f"phase 178 doctor smoke passed ({CHECKS} checks)")


if __name__ == "__main__":
    sys.exit(main())
