"""Do not implicitly map a same-ID package provider of another class or a disabled one."""
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase42_packages_smoke import Handler, SEEN, call, flow, provider, publish
from studio_phase60_stop_and_respond_smoke import run_to_end


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{mock.server_address[1]}/v1"
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder)
            with launch(binary, root / "source.sqlite") as base:
                provider(base, "same-id", "source-model", url)
                publish(base, flow("p214-flow", [
                    {"id": "ask", "kind": "llm", "model": {"provider_id": "same-id", "prompt": "Hi"}}
                ]))
                package = call(base, "/api/packages/export", method="POST", payload={
                    "id": "p214-kit", "name": "Kit", "workflow_ids": ["p214-flow"]})
            for case, override in (
                ("tier", {"classification": "abliterated"}),
                ("disabled", {"enabled": False}),
                ("location", {"locality": "cloud", "base_url": "https://models.example.com/v1",
                              "api_key_env": "NEVER_CALLED_MODEL_KEY"}),
            ):
                with launch(binary, root / f"{case}.sqlite") as base:
                    # Never call the incompatible provider; the cloud address is a placeholder.
                    provider(base, "same-id", "wrong-model", override.get("base_url", url),
                             **{key: value for key, value in override.items() if key != "base_url"})
                    provider(base, "compatible-id", "compatible-model", url)
                    report = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                    need = report["requirements"]["providers"][0]
                    assert need["status"] == "needs_mapping" and not report["ready"], need
                    assert "same-id" not in need["candidates"], need
                    assert "compatible-id" in need["candidates"] and need["suggested"] in need["candidates"], need
                    assert ("same-id" in need["all_local"]) == (case != "disabled"), need
                    preview = call(base, "/api/packages/import", method="POST",
                                   payload={"package": package, "dry_run": True})
                    assert len(preview["blocking"]) == 1 and "same-id" in preview["blocking"][0], preview
                    call(base, "/api/packages/import", method="POST", status=400, payload={"package": package})
                    if case == "disabled":
                        call(base, "/api/packages/import", method="POST", status=400,
                             payload={"package": package, "provider_map": {"same-id": "same-id"}})
                    assert not call(base, "/api/packages")["packages"]
                    call(base, "/api/workflows/p214-flow", status=404)
                    imported = call(base, "/api/packages/import", method="POST",
                                    payload={"package": package, "provider_map": {"same-id": "compatible-id"}})
                    assert not imported["blocking"], imported
                    run = run_to_end(base, "p214-flow", {})
                    assert run["state"] == "succeeded", run
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p214-flow", "title": "Package mapping"})
                    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                                payload={"content": "Answer"})
                    linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
                    assert linked["state"] == "succeeded", linked
            assert len(SEEN["models"]) >= 6 and set(SEEN["models"]) == {"compatible-model"}, SEEN
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 214 package provider mapping and graph/chat execution passed")


if __name__ == "__main__":
    main()
