"""The actual workflow preflight API rejects an ACP binding, not direct chat."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase85.sqlite") as base:
        for identity, kind, enabled in (
            ("test-harness", "acp", True),
            ("off-harness", "acp", False),
            ("test-model", "openai_compatible", True),
        ):
            fields = {"base_url": "http://127.0.0.1:9/v1"} if kind == "openai_compatible" else {}
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": identity, "name": identity, "kind": kind,
                "classification": "standard", "locality": "local",
                "model_id": "model", "enabled": enabled, **fields,
            })

        def report(identity, disabled=False):
            node = {"id": "ask", "kind": "llm",
                    "model": {"provider_id": identity, "prompt": "Hello"}}
            if disabled:
                node["disabled"] = True
            graph = chain("phase85", [node], schema=max_schema())
            return call(base, "/api/workflows/preflight", method="POST",
                        payload={"workspace_id": "default", "graph": graph})

        def codes(result):
            return {check["code"] for check in result["checks"] if check["severity"] == "fail"}

        active = report("test-harness")
        assert not active["ok"] and codes(active) == {"provider_acp_unsupported"}, active
        disabled = report("off-harness")
        assert not disabled["ok"] and codes(disabled) == {"provider_disabled"}, disabled
        skipped = report("test-harness", disabled=True)
        assert skipped["ok"] and "provider_acp_unsupported" not in codes(skipped), skipped
        regular = report("test-model")
        assert regular["ok"], regular

        for fallback, rule in (("test-harness", "test-model"), ("test-model", "test-harness")):
            loop = {"id": "repeat", "kind": "loop", "loop": {
                "items_path": "items", "action_kind": "router",
                "router": {"strategy": "content_route", "provider_chain": ["test-model"],
                           "default_provider_id": fallback,
                           "rules": [{"pattern": "hello", "provider_id": rule}]},
            }}
            graph = chain("phase85-loop", [loop], schema=max_schema())
            nested = call(base, "/api/workflows/preflight", method="POST",
                          payload={"workspace_id": "default", "graph": graph})
            assert not nested["ok"] and codes(nested) == {"provider_acp_unsupported"}, nested
            assert any(check["node_id"] == "repeat" and check["code"] == "provider_acp_unsupported"
                       for check in nested["checks"]), nested

    print("phase 85 preflight ACP smoke passed")


if __name__ == "__main__":
    main()
