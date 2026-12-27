"""Verify image-header evidence and filter invalid attachments in workflows and chat."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase25_api_smoke import PNG_1X1, WORKSPACE, call, media_workflow, publish, run_workflow, scoped, upload


class Recorder(BaseHTTPRequestHandler):
    requests = []

    def log_message(self, *_):
        pass

    def do_POST(self):
        document = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(document)
        reply = json.dumps({"choices": [{"message": {"content": "synthetic response"}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def images(request):
    return [block["image_url"]["url"] for message in request["messages"]
            if isinstance(message["content"], list) for block in message["content"]
            if block.get("type") == "image_url"]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Recorder)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "p88.sqlite") as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": WORKSPACE, "name": "Vision test"})
            good = upload(base, "good.png", PNG_1X1, "image/png")
            wrong = upload(base, "bad.png", b"not an image", "image/png")
            mismatch = upload(base, "wrong.jpg", PNG_1X1, "image/jpeg")
            doc = upload(base, "note.txt", "plain text", "text/plain")
            assert wrong["extracted_meta"]["vision_ready"] is False, wrong
            assert mismatch["extracted_meta"]["vision_ready"] is False, mismatch
            assert good["extracted_meta"]["vision_ready"] is True, good
            assert good["extracted_meta"]["image_validation"] == "header_only", good
            for name, uploaded in [("invalid", wrong), ("mismatch", mismatch), ("document", doc)]:
                result = call(base, scoped("/api/nodes/media/test"), method="POST",
                              payload={"workspace_id": WORKSPACE, "file_id": uploaded["id"], "mode": "vision_payload"})
                assert not result["ok"] and "image" in result["error"], result
                publish(base, media_workflow("p88-" + name, uploaded["id"], "vision_payload"))
                _, run = run_workflow(base, "p88-" + name, {})
                assert run["state"] != "succeeded", run
            publish(base, media_workflow("p88-good", good["id"], "vision_payload"))
            _, run = run_workflow(base, "p88-good", {})
            output = run["output"]["media"]
            assert run["state"] == "succeeded" and output["vision_block"]["file_id"] == good["id"], run

            # The same vault guard applies to direct chat and workflow models.
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "p88-model", "name": "Vision fixture", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "vision-fixture",
                "base_url": f"http://127.0.0.1:{mock.server_port}/v1", "enabled": True,
            })
            flow = media_workflow("p88-model-flow", doc["id"], "extract_text")
            flow["nodes"][1] = {"id": "media", "kind": "llm", "model": {"provider_id": "p88-model", "prompt": "Describe the attachment"}}
            publish(base, flow)
            _, run = run_workflow(base, flow["id"], {"attachments": [wrong["id"], good["id"], mismatch["id"]]})
            assert run["state"] == "succeeded", run
            sent = images(Recorder.requests[-1])
            assert len(sent) == 1 and sent[0].startswith("data:image/png;base64,"), Recorder.requests[-1]
            thread = call(base, scoped("/api/chat/sessions"), method="POST", status=201,
                          payload={"mode": "direct_model", "workspace_id": WORKSPACE, "title": "Vision", "provider_id": "p88-model"})
            call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                 payload={"content": "Describe the attachment", "attachments": [wrong["id"], good["id"]]})
            assert len(images(Recorder.requests[-1])) == 1, Recorder.requests[-1]
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 88 vision readiness smoke passed")


if __name__ == "__main__":
    main()
