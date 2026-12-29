"""A package must declare the credentials and MCP connectors it references."""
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


def connector(base, ident, endpoint, env_name):
    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
        "id": ident, "name": ident, "transport": "http", "endpoint": endpoint,
        "api_key_env": env_name, "tags": [], "enabled": True})


def main():
    http = ThreadingHTTPServer(("127.0.0.1", 0), HttpHandler)
    mcp = ThreadingHTTPServer(("127.0.0.1", 0), McpHandler)
    for server in (http, mcp):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    http_url = f"http://127.0.0.1:{http.server_address[1]}/crm/leads"
    mcp_url = f"http://127.0.0.1:{mcp.server_address[1]}/mcp"
    env = {"P216_SOURCE_CRM": "source-fixture", "P216_TARGET_CRM": "target-fixture",
           "P216_SOURCE_MCP": "source-connector", "P216_TARGET_MCP": "target-connector"}
    os.environ.update(env)
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder)
            with launch(test_binary(), root / "source.sqlite") as base:
                credential(base, "source-crm", "P216_SOURCE_CRM")
                connector(base, "source-mcp", mcp_url, "P216_SOURCE_MCP")
                publish(base, flow("p216-flow", [
                    {"id": "fetch", "kind": "http", "http": {"method": "GET", "url": http_url,
                                                             "credential_profile_id": "source-crm",
                                                             "timeout_ms": 10000, "allow_private_hosts": True}},
                    mcp_node("lookup", "source-mcp", "lookup", arguments={"topic": "package"}),
                ]))
                package = call(base, "/api/packages/export", method="POST", payload={
                    "id": "p216-kit", "name": "Kit", "workflow_ids": ["p216-flow"]})
            assert digest(package) == package["integrity"]["sha256"]
            with launch(test_binary(), root / "target.sqlite") as base:
                credential(base, "target-crm", "P216_TARGET_CRM")
                connector(base, "target-mcp", mcp_url, "P216_TARGET_MCP")
                for group, label in (("credentials", "credential"), ("mcp_connectors", "MCP connector")):
                    need = package["requirements"][group][0]
                    for entries, message in (
                        ([], f"workflow {label} reference missing"),
                        ([need, need], f"duplicate {label}"),
                        ([{}], f"{label} requirement must have an id"),
                        ({}, f"{label} requirements must be an array"),
                    ):
                        bad = copy.deepcopy(package)
                        bad["requirements"][group] = entries
                        bad["integrity"]["sha256"] = digest(bad)
                        for path, extra in (("/api/packages/inspect", {}),
                                            ("/api/packages/import", {"dry_run": True}),
                                            ("/api/packages/import", {"dry_run": False})):
                            reply = call(base, path, method="POST", status=400,
                                         payload={"package": bad, **extra})
                            assert message in reply["message"], reply
                assert not call(base, "/api/packages")["packages"]
                call(base, "/api/workflows/p216-flow", status=404)
                assert not HTTP_SEEN["crm"] and not MCP_SEEN["calls"]
                report = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                assert not report["ready"], report
                imported = call(base, "/api/packages/import", method="POST", payload={
                    "package": package, "credential_map": {"source-crm": "target-crm"},
                    "connector_map": {"source-mcp": "target-mcp"}})
                assert not imported["blocking"], imported
                run = run_to_end(base, "p216-flow", {})
                assert run["state"] == "succeeded", run
                assert step(run, "lookup")["output"]["mcp_text"] == "facts about package", run
                thread = call(base, "/api/chat/sessions", method="POST", status=201,
                              payload={"mode": "workflow", "workflow_id": "p216-flow", "title": "Mapped resources"})
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Answer"})
                linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                assert linked["state"] == "succeeded", linked
                assert step(linked, "lookup")["output"]["mcp_text"] == "facts about package", linked
            assert len(HTTP_SEEN["crm"]) == 2 and set(HTTP_SEEN["crm"]) == {"Bearer " + env["P216_TARGET_CRM"]}
            assert len(MCP_SEEN["calls"]) == 2 and set(MCP_SEEN["auth"]) == {"Bearer " + env["P216_TARGET_MCP"]}
    finally:
        http.shutdown()
        mcp.shutdown()
        http.server_close()
        mcp.server_close()
        for name in env:
            os.environ.pop(name, None)
    print("phase 216 credential and connector requirements and graph/chat execution passed")


if __name__ == "__main__":
    main()
