"""Phase 161: `reddington export`, `reddington import` and `reddington audit`.

The commands are run for real against the SQLite file of a running Studio,
and what they write and read is compared with what the Studio's own API
says: an exported file is the API's bundle, an imported workflow is listed,
runs, and is in the audit log under the actor `cli`.
"""
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, transform
from studio_phase154_http_form_body_smoke import save

CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def cli(db, *arguments, code=0):
    done = subprocess.run([str(test_binary()), *map(str, arguments)], capture_output=True, text=True, timeout=120,
                          env={**os.environ, "REDDINGTON_DB": str(db)})
    assert done.returncode == code, (arguments, done.returncode, done.stdout[-600:], done.stderr[-600:])
    return done


def report(db, *arguments, code=0):
    return json.loads(cli(db, *arguments, code=code).stdout)


def flow(workflow_id, text="one"):
    document = chain(workflow_id, [transform("say", operation="template", template=json.dumps({"said": text}))])
    document["name"] = f"Flow {workflow_id}"
    return document


def stored(base, workspace=None):
    path = "/api/workflows" + (f"?workspace_id={workspace}" if workspace else "")
    return sorted(item["id"] for item in call(base, path))


def everywhere(base):
    """The workflows of both workspaces of the second instance."""
    return sorted(stored(base, "default") + stored(base, "lab"))


def export_checks(base, db, out):
    # One workflow, to standard output: the bundle the Studio's export gives, revision and all.
    printed = json.loads(cli(db, "export", "flow-a").stdout)
    check(printed == call(base, "/api/workflows/flow-a/export"), printed)
    check(printed["revision"] == 2 and printed["workflow"]["name"] == "Flow flow-a, again", printed)
    first = json.loads(cli(db, "export", "flow-a", "--revision", "1").stdout)
    check(first == call(base, "/api/workflows/flow-a/export?revision=1") and first["revision"] == 1, first)

    # To a file: the same text, and a file that was there is replaced whole.
    target = out / "single.json"
    target.write_text("what was here before, longer than nothing" * 400)
    said = report(db, "export", "flow-a", "--out", target)
    check(said == {"exported": [{"id": "flow-a", "revision": 2, "file": str(target)}], "refused": []}, said)
    check(json.loads(target.read_text()) == printed and target.read_text().endswith("}\n"))
    check(sorted(path.name for path in out.iterdir()) == ["single.json"], list(out.iterdir()))

    # All of them, one file each; or one workspace's.
    everything = report(db, "export", "--all", "--out", out / "all")
    check(sorted(item["id"] for item in everything["exported"]) == ["flow-a", "flow-b"] and everything["refused"] == [], everything)
    check(sorted(path.name for path in (out / "all").iterdir()) == ["flow-a.json", "flow-b.json"])
    check(json.loads((out / "all" / "flow-b.json").read_text()) == call(base, "/api/workflows/flow-b/export"))
    ops = report(db, "export", "--all", "--workspace", "ops", "--out", out / "ops")
    check([item["id"] for item in ops["exported"]] == ["flow-b"], ops)
    check(sorted(path.name for path in (out / "ops").iterdir()) == ["flow-b.json"])

    # What cannot be exported says why, and writes nothing.
    for arguments, words in (
        (("export", "nope"), "no workflow nope"),
        (("export", "flow-a", "--revision", "9"), "no workflow flow-a (or no such revision)"),
        (("export", "--all", "--workspace", "nowhere", "--out", out / "none"), "no workspace nowhere"),
        (("export", "flow-a", "--out", out / "all"), "is a folder"),
        (("export", "flow-a", "--bogus"), "unknown option --bogus"),
        (("export",), "give one workflow id, or --all"),
    ):
        check(words in cli(db, *arguments, code=64).stderr, arguments)
    check(not (out / "none").exists())


def import_checks(source, base, db, tmp):
    files = source / "all"
    before = everywhere(base)

    # Nothing is written unless every file passes: bad JSON, secret material, a missing workspace.
    broken = tmp / "broken.json"
    broken.write_text("{not json")
    check("not valid JSON" in cli(db, "import", files / "flow-a.json", broken, code=64).stderr)
    leaking = json.loads((files / "flow-a.json").read_text())
    # Built here, so that no key-shaped text stands in the repository.
    # In the name, which no node's own rules look at: only the check of the whole document finds it.
    leaking["workflow"]["name"] = "Flow api_" + "key=abc"
    leak = tmp / "leak.json"
    leak.write_text(json.dumps(leaking))
    refused = cli(db, "import", files / "flow-b.json", leak, code=64).stderr
    check("leak.json" in refused and "secret material" in refused, refused)
    check("abc" not in refused, refused)
    check("no workspace nowhere" in cli(db, "import", files / "flow-a.json", "--workspace", "nowhere", code=64).stderr)
    twice = tmp / "twice.json"
    twice.write_text((files / "flow-a.json").read_text())
    check("more than one file" in cli(db, "import", files / "flow-a.json", twice, "--replace", code=64).stderr)
    huge = tmp / "huge.json"
    huge.write_text(" " * (2 * 1024 * 1024 + 1))
    check("exceeds 2 MiB" in cli(db, "import", huge, code=64).stderr)
    check("at least one workflow file" in cli(db, "import", "--replace", code=64).stderr)
    check(everywhere(base) == before == [], everywhere(base))

    # Two files into a workspace: new workflows, the documents that were exported.
    done = report(db, "import", files / "flow-a.json", files / "flow-b.json", "--workspace", "lab")["imported"]
    check([(item["id"], item["status"], item["revision"], item["workspace"]) for item in done]
          == [("flow-a", "created", 1, "lab"), ("flow-b", "created", 1, "lab")], done)
    check(stored(base, "lab") == ["flow-a", "flow-b"] and stored(base, "default") == [], everywhere(base))
    exported = json.loads((files / "flow-a.json").read_text())["workflow"]
    check(call(base, "/api/workflows/flow-a/export")["workflow"] == exported)

    # The same file again, as the Studio's import does it: another workflow under a free id.
    again = report(db, "import", files / "flow-a.json")["imported"][0]
    check(again["status"] == "created" and again["renamed_from"] == "flow-a" and again["id"] != "flow-a"
          and again["workspace"] == "default", again)
    copy = again["id"]
    check(call(base, f"/api/workflows/{copy}/export")["workflow"] == {**exported, "id": copy})

    # With --replace: the same document writes nothing; a changed one is the next revision, where the workflow is.
    same = report(db, "import", files / "flow-a.json", "--replace", "--workspace", "default")["imported"][0]
    check((same["status"], same["revision"], same["workspace"]) == ("unchanged", 1, "lab"), same)
    changed = json.loads((files / "flow-a.json").read_text())
    changed["workflow"]["name"] = "Flow flow-a, from a file"
    # A plain document, without the bundle around it, is taken too.
    plain = tmp / "plain.json"
    plain.write_text(json.dumps(changed["workflow"]))
    updated = report(db, "import", plain, "--replace")["imported"][0]
    check((updated["id"], updated["status"], updated["revision"], updated["workspace"]) == ("flow-a", "updated", 2, "lab"), updated)
    live = call(base, "/api/workflows/flow-a/export")
    check(live["revision"] == 2 and live["workflow"]["name"] == "Flow flow-a, from a file", live)
    check(json.loads(cli(db, "export", "flow-a", "--revision", "1").stdout)["workflow"] == exported)
    check(everywhere(base) == sorted(["flow-a", "flow-b", copy]) and stored(base, "default") == [copy], everywhere(base))

    # What came in runs.
    ran = json.loads(cli(db, "run", "--workflow", "flow-a").stdout)
    check(ran["state"] == "succeeded" and ran["revision"] == 2, ran)
    return copy


def audit_checks(base, db, copy):
    # The imports are in the log, under the actor of these commands and in the workflow's workspace.
    mine = report(db, "audit", "--actor", "cli")
    seen = [(event["entity_id"], event["action"], event["workspace_id"], event["actor_role"]) for event in mine]
    check(sorted(seen) == sorted([("flow-a", "create", "lab", "local"), ("flow-b", "create", "lab", "local"),
                                  (copy, "create", "default", "local"), ("flow-a", "update", "lab", "local")]), seen)
    # Newest first, and it is the log the Studio shows.
    check(mine[0]["entity_id"] == "flow-a" and mine[0]["action"] == "update", mine[0])
    shown = {event["id"] for event in call(base, "/api/audit?workspace_id=lab")["events"]}
    check({event["id"] for event in mine if event["workspace_id"] == "lab"} <= shown, shown)

    check([event["entity_id"] for event in report(db, "audit", "--workspace", "default", "--entity", "workflow")] == [copy])
    check([event["action"] for event in report(db, "audit", "--action", "update")] == ["update"])
    check(len(report(db, "audit", "--limit", "1")) == 1)
    found = report(db, "audit", "--search", "FLOW-B")
    check([event["entity_id"] for event in found] == ["flow-b"], found)
    check(report(db, "audit", "--search", "no such words") == [])
    # The Studio's own search goes through the same query.
    check([event["entity_id"] for event in call(base, "/api/audit?q=flow-b&limit=1")["events"]] == ["flow-b"])

    lines = cli(db, "audit", "--actor", "cli", "--format", "csv").stdout.splitlines()
    check(lines[0] == "id,workspace_id,entity_type,entity_id,entity_name,action,summary,created_at,actor,actor_role", lines[0])
    check(len(lines) == 5 and all(line.endswith(",cli,local") for line in lines[1:]), lines)

    for arguments, words in ((("audit", "--entity", "nonsense"), "invalid audit entity type"),
                             (("audit", "--action", "nonsense"), "invalid audit action"),
                             (("audit", "--format", "xml"), "--format is json or csv"),
                             (("audit", "--limit", "0"), "positive integer")):
        check(words in cli(db, *arguments, code=64).stderr, arguments)


def refused_export(db, out):
    """A stored workflow that holds secret material (from before saving refused it) is not written out."""
    with sqlite3.connect(db) as connection:
        document, = connection.execute("SELECT document FROM revisions WHERE workflow_id='flow-b' AND revision=1").fetchone()
        connection.execute("UPDATE revisions SET document=? WHERE workflow_id='flow-b' AND revision=1",
                           (document.replace("two", "api_" + "key=abc"),))
    done = cli(db, "export", "flow-b", code=64)
    check("secret material" in done.stderr and done.stdout == "" and "abc" not in done.stderr, done.stderr)
    said = report(db, "export", "--all", "--out", out / "partly", code=1)
    check([item["id"] for item in said["exported"]] == ["flow-a"] and len(said["refused"]) == 1, said)
    check(said["refused"][0]["id"] == "flow-b" and "secret material" in said["refused"][0]["error"], said)
    check(sorted(path.name for path in (out / "partly").iterdir()) == ["flow-a.json"])
    check("abc" not in json.dumps(said))


def main():
    with TemporaryDirectory() as raw:
        tmp = Path(raw)
        first, second, out = tmp / "first.sqlite", tmp / "second.sqlite", tmp / "out"
        out.mkdir()
        # The commands run beside a Studio that has the same file open.
        with launch(test_binary(), first) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
            save(base, flow("flow-a"))
            renamed = {**flow("flow-a"), "name": "Flow flow-a, again"}
            call(base, "/api/workflows", method="POST", status=201, payload={"workflow": renamed, "expected_revision": 1})
            save(base, flow("flow-b", "two"), workspace="ops")
            export_checks(base, first, out)
        refused_export(first, out)
        with launch(test_binary(), second) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "lab", "name": "Lab"})
            copy = import_checks(out, base, second, tmp)
            audit_checks(base, second, copy)
    print(json.dumps({"studio_phase161_cli_export_import": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
