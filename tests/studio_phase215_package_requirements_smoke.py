"""A hash-valid package cannot omit or repeat a referenced provider requirement."""
import copy
import hashlib
import json
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase42_packages_smoke import Handler, SEEN, call, flow, provider, publish
from studio_phase60_stop_and_respond_smoke import run_to_end


def digest(package):
    body = {key: value for key, value in package.items() if key != "integrity"}
    return hashlib.sha256(json.dumps(body, sort_keys=True, ensure_ascii=False,
                                     separators=(",", ":")).encode()).hexdigest()


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{mock.server_address[1]}/v1"
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder)
            with launch(test_binary(), root / "source.sqlite") as base:
                provider(base, "same-id", "source-model", url)
                publish(base, flow("p215-flow", [
                    {"id": "ask", "kind": "llm", "model": {"provider_id": "same-id", "prompt": "Hi"}}
                ]))
                package = call(base, "/api/packages/export", method="POST", payload={
                    "id": "p215-kit", "name": "Kit", "workflow_ids": ["p215-flow"]})
            assert digest(package) == package["integrity"]["sha256"], "canonical digest mismatch"
            need = package["requirements"]["providers"][0]
            with launch(test_binary(), root / "target.sqlite") as base:
                provider(base, "same-id", "wrong-model", url, classification="abliterated")
                provider(base, "compatible-id", "compatible-model", url)
                for entries, message in (
                    ([], "missing from requirements"),
                    ([need, need], "duplicate provider requirement"),
                    ([{"name": "No identifier"}], "must have an id"),
                    ({"id": "same-id"}, "must be an array"),
                ):
                    bad = copy.deepcopy(package)
                    bad["requirements"]["providers"] = entries
                    bad["integrity"]["sha256"] = digest(bad)
                    for path, extra in (("/api/packages/inspect", {}),
                                        ("/api/packages/import", {"dry_run": True}),
                                        ("/api/packages/import", {"dry_run": False})):
                        reply = call(base, path, method="POST", status=400,
                                     payload={"package": bad, **extra})
                        assert message in reply["message"], reply
                assert not call(base, "/api/packages")["packages"]
                call(base, "/api/workflows/p215-flow", status=404)
                assert not SEEN["models"], SEEN
                report = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                assert not report["ready"]
                imported = call(base, "/api/packages/import", method="POST",
                                payload={"package": package, "provider_map": {"same-id": "compatible-id"}})
                assert not imported["blocking"], imported
                run = run_to_end(base, "p215-flow", {})
                assert run["state"] == "succeeded", run
                thread = call(base, "/api/chat/sessions", method="POST", status=201,
                              payload={"mode": "workflow", "workflow_id": "p215-flow", "title": "Imported package"})
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Answer"})
                linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                assert linked["state"] == "succeeded", linked
            assert len(SEEN["models"]) >= 2 and set(SEEN["models"]) == {"compatible-model"}, SEEN
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 215 provider requirements and graph/chat execution passed")


if __name__ == "__main__":
    main()
