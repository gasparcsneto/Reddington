"""The web research templates fetch requested pages and use a real local model call."""
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase28_api_smoke import WORKSPACE, call, run_workflow, scoped
from studio_phase66_honest_steps_smoke import provider


class SiteAndModel(BaseHTTPRequestHandler):
    pages = []
    prompts = []

    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path not in ("/alpha", "/beta"):
            self.send_error(404)
            return
        label = self.path[1:]
        self.pages.append(label)
        body = (f"<html><head><title>{label.title()} source</title></head>"
                f"<body><article><h1>{label.title()}</h1><p>{label}-only-evidence</p>"
                "</article></body></html>").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = json.dumps(request["messages"])
        self.prompts.append(prompt)
        label = "alpha" if "alpha-only-evidence" in prompt else "beta" if "beta-only-evidence" in prompt else "missing"
        reply = f"Model reviewed {label}."
        self.send_response(200)
        if request.get("stream"):
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            frame = json.dumps({"choices": [{"delta": {"content": reply}}]})
            self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
        else:
            body = json.dumps({"choices": [{"message": {"content": reply}}]}).encode()
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)


def instantiate(base, identity):
    result = call(base, scoped(f"/api/workflow-templates/{identity}/instantiate"),
                  method="POST", status=201, payload={})["workflow"]
    workflow = result["workflow"]
    reader = next(node for node in workflow["nodes"] if node["kind"] == "web_extract")
    router = next(node for node in workflow["nodes"] if node["kind"] == "router")
    assert reader["web_extract"]["url"] == "{{input.url}}" and not reader["web_extract"].get("html_input")
    assert not router.get("pin_enabled") and not router.get("pinned_output")
    # The operator selects a configured local provider; the template's actual
    # URL, extraction, prompts, row mapping and notify behavior stay unchanged.
    router["router"]["provider_chain"] = ["p90-model"]
    call(base, scoped("/api/workflows"), method="POST", status=201,
         payload={"workflow": workflow, "expected_revision": result["revision"]})
    return workflow["id"]


def step(run, identity):
    return next(item for item in run["steps"] if item["node_id"] == identity)["output"]


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), SiteAndModel)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    endpoint = f"http://127.0.0.1:{server.server_port}"
    old = os.environ.get("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT")
    os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"  # local fixture only
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "p90.sqlite") as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": WORKSPACE, "name": "Live templates"})
            provider(base, "p90-model", endpoint + "/v1")
            digest = instantiate(base, "web-research-digest-agent")
            crm = instantiate(base, "web-research-data-table-crm")
            _, digest_run = run_workflow(base, digest, {"url": endpoint + "/alpha"})
            assert digest_run["state"] == "succeeded", digest_run
            assert step(digest_run, "reader")["ingested_doc_id"], digest_run
            assert step(digest_run, "digest")["reply"] == "Model reviewed alpha.", digest_run
            for label in ("alpha", "beta"):
                _, run = run_workflow(base, crm, {"url": endpoint + "/" + label})
                assert run["state"] == "succeeded", run
                assert step(run, "reader")["title"] == label.title() + " source", run
                assert step(run, "classify")["reply"] == f"Model reviewed {label}.", run
                assert step(run, "crm")["ok"] is True, run
            table = next(item for item in call(base, scoped("/api/tables"))["tables"] if item["name"] == "research_crm")
            assert table["row_count"] == 2, table
            rows = [item["row"] for item in call(base, scoped(f"/api/tables/{table['id']}/rows"))["rows"]]
            assert {r["url"] for r in rows} == {endpoint + "/alpha", endpoint + "/beta"}, rows
            assert {r["title"] for r in rows} == {"Alpha source", "Beta source"}, rows
            assert {r["summary"] for r in rows} == {"Model reviewed alpha.", "Model reviewed beta."}, rows
            assert SiteAndModel.pages == ["alpha", "alpha", "beta"], SiteAndModel.pages
            assert len(SiteAndModel.prompts) == 3 and "beta-only-evidence" in SiteAndModel.prompts[-1]
    finally:
        if old is None:
            os.environ.pop("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", None)
        else:
            os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = old
        server.shutdown()
        server.server_close()
    print("phase 90 live research templates smoke passed")


if __name__ == "__main__":
    main()
