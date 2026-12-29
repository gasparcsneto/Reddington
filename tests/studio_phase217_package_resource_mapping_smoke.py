"""Package import refuses coincident but incompatible credential and connector IDs."""
import copy
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase37_subworkflow_mcp_smoke import Handler as McpHandler, SEEN as MCP_SEEN, mcp_node
from studio_phase42_packages_smoke import Handler as HttpHandler, SEEN as HTTP_SEEN, call, credential, flow, publish
from studio_phase60_stop_and_respond_smoke import run_to_end, step
from studio_phase215_package_requirements_smoke import digest
from studio_phase216_package_resource_requirements_smoke import connector


def main():
    http = ThreadingHTTPServer(("127.0.0.1", 0), HttpHandler)
    mcp = ThreadingHTTPServer(("127.0.0.1", 0), McpHandler)
    for server in (http, mcp):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    http_url = f"http://127.0.0.1:{http.server_address[1]}/crm/leads"
    mcp_url = f"http://127.0.0.1:{mcp.server_address[1]}/mcp"
    env = {"P217_SOURCE_CRM": "source-fixture", "P217_TARGET_CRM": "target-fixture",
           "P217_SOURCE_MCP": "source-connector", "P217_TARGET_MCP": "target-connector"}
    os.environ.update(env)
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder)
            with launch(test_binary(), root / "source.sqlite") as base:
                credential(base, "shared-crm", "P217_SOURCE_CRM")
                connector(base, "shared-mcp", mcp_url, "P217_SOURCE_MCP")
                publish(base, flow("p217-flow", [
                    {"id": "fetch", "kind": "http", "http": {"method": "GET", "url": http_url,
                                                             "credential_profile_id": "shared-crm",
                                                             "timeout_ms": 10000, "allow_private_hosts": True}},
                    mcp_node("lookup", "shared-mcp", "lookup", arguments={"topic": "mapping"}),
                ]))
                package = call(base, "/api/packages/export", method="POST", payload={
                    "id": "p217-kit", "name": "Kit", "workflow_ids": ["p217-flow"]})
            with launch(test_binary(), root / "target.sqlite") as base:
                call(base, "/api/credentials", method="POST", status=201, payload={
                    "id": "shared-crm", "name": "Wrong kind", "kind": "api_key_header",
                    "env_var_name": "P217_SOURCE_CRM"})
                call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                    "id": "shared-mcp", "name": "Wrong transport", "transport": "builtin",
                    "tags": [], "enabled": True})
                call(base, "/api/mcp-connectors", method="POST", status=201, payload={
                    "id": "disabled-mcp", "name": "Disabled", "transport": "http", "endpoint": mcp_url,
                    "api_key_env": "P217_SOURCE_MCP", "tags": [], "enabled": False})
                credential(base, "good-crm", "P217_TARGET_CRM")
                connector(base, "good-mcp", mcp_url, "P217_TARGET_MCP")
                report = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                assert not report["ready"], report
                for group, correct in (("credentials", "good-crm"), ("mcp_connectors", "good-mcp")):
                    need = report["requirements"][group][0]
                    assert need["status"] == "incompatible", need
                    assert need["candidates"] == [correct] and need["suggested"] == correct, need
                # Missing type information cannot silently bind the matching local ID.
                unknown = copy.deepcopy(package)
                unknown["requirements"]["credentials"][0].pop("kind")
                unknown["integrity"]["sha256"] = digest(unknown)
                need = call(base, "/api/packages/inspect", method="POST", payload={"package": unknown})[
                    "requirements"]["credentials"][0]
                assert need["status"] == "incompatible" and need["suggested"] is None, need
                preview = call(base, "/api/packages/import", method="POST",
                               payload={"package": package, "dry_run": True})
                assert len(preview["blocking"]) == 2, preview
                for maps, expected in (({}, "incompatible or unverified local match"),
                                       ({"credential_map": {"shared-crm": "shared-crm"}}, "incompatible or disabled"),
                                       ({"connector_map": {"shared-mcp": "shared-mcp"}}, "incompatible or disabled"),
                                       ({"connector_map": {"shared-mcp": "disabled-mcp"}}, "incompatible or disabled")):
                    rejected = call(base, "/api/packages/import", method="POST", status=400,
                                    payload={"package": package, **maps})
                    assert expected in rejected["message"], rejected
                call(base, "/api/workflows/p217-flow", status=404)
                assert not call(base, "/api/packages")["packages"]
                assert not HTTP_SEEN["crm"] and not MCP_SEEN["calls"]
                imported = call(base, "/api/packages/import", method="POST", payload={
                    "package": package, "credential_map": {"shared-crm": "good-crm"},
                    "connector_map": {"shared-mcp": "good-mcp"}})
                assert not imported["blocking"], imported
                run = run_to_end(base, "p217-flow", {})
                assert run["state"] == "succeeded", run
                assert step(run, "lookup")["output"]["mcp_text"] == "facts about mapping", run
                thread = call(base, "/api/chat/sessions", method="POST", status=201,
                              payload={"mode": "workflow", "workflow_id": "p217-flow", "title": "Mapped resources"})
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Answer"})
                linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                assert linked["state"] == "succeeded", linked
                assert step(linked, "lookup")["output"]["mcp_text"] == "facts about mapping", linked
            assert len(HTTP_SEEN["crm"]) == 2 and set(HTTP_SEEN["crm"]) == {"Bearer " + env["P217_TARGET_CRM"]}
            assert len(MCP_SEEN["calls"]) == 2 and set(MCP_SEEN["auth"]) == {"Bearer " + env["P217_TARGET_MCP"]}
    finally:
        http.shutdown()
        mcp.shutdown()
        http.server_close()
        mcp.server_close()
        for name in env:
            os.environ.pop(name, None)
    print("phase 217 package resource type matching and graph/chat execution passed")


if __name__ == "__main__":
    main()
