"""Owner-scoped passive risk reports persist without exercising any workflow."""
import base64
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call, new_member


WORKSPACE = "p255"
OTHER = "p255-other"
REPORTS = "/api/system/security-reports"
SUPPRESSED = "synthetic-excluded-report-input"
REFERENCE = "P255_FIXTURE_REFERENCE"


def scoped(path, workspace=WORKSPACE):
    return f"{path}?workspace_id={workspace}"


def flow(identifier, nodes, mode="auto"):
    return {
        "schema_version": 32,
        "id": identifier,
        "name": SUPPRESSED,
        "permission_mode": mode,
        "nodes": nodes,
        "edges": [
            {"from": left["id"], "to": right["id"], "from_port": "main", "to_port": "main"}
            for left, right in zip(nodes, nodes[1:])
        ],
    }


def save(base, owner, workflow, *, expected=None, workspace=WORKSPACE):
    return call(base, scoped("/api/workflows", workspace), token=owner, method="POST", status=201,
                payload={"workflow": workflow, "expected_revision": expected})["revision"]


def trigger(base, owner, name, *, auth=None, ip_filter=False, expected=None):
    binding = {"trigger_type": "webhook", "path": name, "method": "POST"}
    if auth is not None:
        binding["options"] = {"auth": auth}
        binding["secret_env"] = REFERENCE
    if ip_filter:
        binding["options"] = {"allowed_ips": ["192.0.2.42"]}
    revision = save(base, owner, flow(name, [
        {"id": "hook", "kind": "trigger", "trigger": binding},
        {"id": "reply", "kind": "set", "fields": {"ready": True}},
    ]), expected=expected)
    call(base, scoped("/api/triggers/sync"), token=owner, method="POST",
         payload={"workflow_id": name, "publication_revision": revision})
    return revision


def http_flow(file_id, mode="auto", *, private=False, credentials=False, mutations=False):
    http = {"method": "POST", "url": f"https://example.invalid/{SUPPRESSED}", "allow_private_hosts": private}
    if credentials:
        http["credential_profile_id"] = "unknown-p255-profile"
    return flow("p255-http", [
        {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
        {"id": "send", "kind": "http", "http": http},
        {"id": "records", "kind": "data_table", "data_table": {
            "table_name": "p255_records", "operation": "insert" if mutations else "query",
        }},
        {"id": "asset", "kind": "media", "media": {
            "file_id": file_id, "mode": "ingest_knowledge" if mutations else "extract_text",
        }},
        {"id": "pinned", "kind": "http", "permission_mode": "full_access",
         "pin_enabled": True, "pinned_output": {"synthetic": True},
         "http": {"method": "POST", "url": "https://example.invalid/", "allow_private_hosts": True}},
        {"id": "disabled", "kind": "http", "disabled": True, "permission_mode": "full_access",
         "http": {"method": "POST", "url": "https://example.invalid/", "allow_private_hosts": True}},
    ], mode)


def report(base, owner, workspace=WORKSPACE):
    return call(base, scoped(REPORTS, workspace), token=owner, method="POST", status=201)


def counts(path):
    with sqlite3.connect(path) as db:
        return tuple(db.execute(f"SELECT count(*) FROM {table}").fetchone()[0]
                     for table in ("runs", "workflow_permission_gates", "workflow_dispatch_receipts"))


def check_product(base, database, owner, editor, viewer):
    for identity in (editor, viewer):
        call(base, scoped(REPORTS), token=identity, status=403)
        call(base, scoped(REPORTS), token=identity, method="POST", status=403)
        call(base, scoped("/api/audit"), token=identity, status=403)
    call(base, REPORTS, token=owner, status=400)
    call(base, scoped(REPORTS, "p255-does-not-exist"), token=owner, method="POST", status=404)
    for workspace in (WORKSPACE, OTHER):
        call(base, "/api/workspaces", token=owner, method="POST", status=201,
             payload={"id": workspace, "name": workspace})
        assert call(base, scoped(REPORTS, workspace), token=owner) == {"reports": []}

    before = counts(database)
    asset = call(base, scoped("/api/files/upload"), token=owner, method="POST", payload={
        "filename": f"{SUPPRESSED}.txt", "mime_type": "text/plain",
        "content_base64": base64.b64encode(SUPPRESSED.encode()).decode(),
    })["file"]["id"]
    safe_http = save(base, owner, http_flow(asset))
    planned = http_flow(asset, "plan", private=True, mutations=True)
    planned["id"] = "p255-plan"
    for node in planned["nodes"]:
        node["permission_mode"] = "full_access"
    save(base, owner, planned)
    safe_hook = trigger(base, owner, "p255-hook", auth="basic")
    trigger(base, owner, "p255-ip-hook", ip_filter=True)
    # An old non-default registration without a key reference fails closed.
    with sqlite3.connect(database) as db:
        db.execute("UPDATE trigger_registrations SET auth_env_var=NULL WHERE workflow_id='p255-hook'")
    clean = report(base, owner)
    assert clean["report_version"] == 1 and clean["findings"] == [], clean
    assert clean["coverage"]["workflows_examined"] == 4 and clean["coverage"]["webhooks_examined"] == 2, clean
    assert not clean["coverage"]["truncated"] and clean["not_evaluated"], clean

    risky_http = save(base, owner, http_flow(asset, "full_access", private=True, credentials=True,
                                             mutations=True), expected=safe_http)
    risky_hook = trigger(base, owner, "p255-hook", expected=safe_hook)
    # Publish one app in each workspace; reports only see their own workspace.
    for workspace, name in [(WORKSPACE, "p255-app"), (OTHER, "p255-foreign-app")]:
        save(base, owner, flow(name, [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "reply", "kind": "set", "fields": {"ready": True}},
        ]), workspace=workspace)
        call(base, scoped(f"/api/workflows/{name}/publish", workspace), token=owner, method="POST",
             status=201, payload={"title": SUPPRESSED, "slug": name, "mode": "form"})
    finding = report(base, owner)
    by_rule = {item["rule_id"]: item for item in finding["findings"]}
    assert len(by_rule) == len(finding["findings"]) == 7, finding
    assert by_rule["http_mutation_without_approval"]["node_id"] == "send", finding
    assert by_rule["http_mutation_without_approval"]["revision"] == risky_http, finding
    assert by_rule["table_mutation_without_approval"]["category"] == "database", finding
    assert by_rule["table_mutation_without_approval"]["node_id"] == "records", finding
    assert by_rule["vault_ingest_without_approval"]["category"] == "files", finding
    assert by_rule["vault_ingest_without_approval"]["node_id"] == "asset", finding
    assert by_rule["webhook_without_auth"]["revision"] == risky_hook, finding
    assert by_rule["app_without_auth"]["workflow_id"] == "p255-app", finding
    presentation = json.dumps(finding)
    assert all(hidden not in presentation for hidden in (SUPPRESSED, REFERENCE, asset, "p255_records")), finding
    foreign = report(base, owner, OTHER)
    assert [row["workflow_id"] for row in foreign["findings"]] == ["p255-foreign-app"], foreign

    save(base, owner, http_flow(asset), expected=risky_http)
    trigger(base, owner, "p255-hook", auth="signature", expected=risky_hook)
    call(base, scoped("/api/workflows/p255-app/publish"), token=owner, method="DELETE", status=204)
    fixed = report(base, owner)
    assert fixed["findings"] == [], fixed
    assert counts(database) == before, "passive reports must not start or approve work"
    expected = {"reports": [fixed, finding, clean]}
    assert call(base, scoped(REPORTS), token=owner) == expected, expected
    assert call(base, scoped(REPORTS, OTHER), token=owner) == {"reports": [foreign]}
    events = call(base, scoped("/api/audit"), token=owner)["events"]
    archived = [event for event in events
                if (event["metadata_json"] or {}).get("report_kind") == "security_risk"]
    assert {event["id"] for event in archived} == {item["id"] for item in expected["reports"]}
    assert {event["actor_role"] for event in archived} == {"owner"}
    return expected


def signin(base, member, secret):
    return call(base, "/api/session", method="POST", payload={"id": member, "token": secret})["token"]


def main():
    binary = test_binary()
    with TemporaryDirectory() as folder:
        root = Path(folder)
        path = root / "risk-report.sqlite"
        entries, tokens = [], {}
        for role in ("owner", "editor", "viewer"):
            entry, tokens[role] = new_member(binary, f"p255-{role}", role)
            entries.append(entry)
        auth = root / "auth.json"
        auth.touch(mode=0o600)
        auth.write_text(json.dumps(entries))
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(auth)}):
            with launch(binary, path) as base:
                sessions = {role: signin(base, f"p255-{role}", secret) for role, secret in tokens.items()}
                expected = check_product(base, path, sessions["owner"], sessions["editor"], sessions["viewer"])
            with launch(binary, path) as base:
                owner = signin(base, "p255-owner", tokens["owner"])
                actual = call(base, scoped(REPORTS), token=owner)
                assert actual == expected, "the saved reports changed after server restart"
    print(json.dumps({"studio_phase255_security_report": "passed"}))


if __name__ == "__main__":
    main()
