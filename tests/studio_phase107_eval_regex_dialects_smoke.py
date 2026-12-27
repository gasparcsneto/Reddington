"""The grouped evaluation dialect is opt-in; old patterns keep their meaning."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from stand_in_model import serving
from studio_phase60_stop_and_respond_smoke import call


def case(case_id, pattern, dialect=None):
    assertions = {"regex": pattern}
    if dialect:
        assertions["regex_dialect"] = dialect
    return {"id": case_id, "name": case_id, "input": "Reply normally.",
            "assertions": assertions}


def main():
    with serving() as model, TemporaryDirectory() as tmp:
        database = Path(tmp) / "regex.sqlite"
        with launch(test_binary(), database) as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "regex-model", "name": "Regex stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "stand-in",
                "base_url": model, "enabled": True})
            root = "/api/evals/suites"
            definition = {"id": "regex-suite", "name": "Pattern dialects",
                          "target_provider_ids": ["regex-model"],
                          "cases": [
                              case("legacy", "model (reply|answer)"),
                              case("grouped", "model (reply|answer)", "grouped"),
                              case("nested", r"^Stand-in (model )?(reply|answer) for the smoke\.$", "grouped"),
                              case("no-match", r"^(red|blue)+$", "grouped"),
                              case("old-literal", r"Stand-in model reply", "legacy"),
                          ]}
            for bad in ("(?=reply)", "reply{2}", r"(reply)\1", "a||b"):
                call(base, root, method="POST", status=400,
                     payload={**definition, "cases": [case("bad", bad, "grouped")]})
            saved = call(base, root, method="POST", status=201, payload=definition)
            patterns = {c["id"]: c["assertions"] for c in saved["cases"]}
            assert "regex_dialect" not in patterns["legacy"]
            assert patterns["grouped"]["regex_dialect"] == "grouped"
            run = call(base, root + "/regex-suite/run", method="POST", payload={})
            assert run["status"] == "completed", run
            results = {r["case_id"]: r for r in run["results"]}
            assert all(results[k]["passed"] for k in ("grouped", "nested", "old-literal")), results
            for k in ("legacy", "no-match"):
                assert not results[k]["passed"], results[k]
                assert results[k]["assertions"][0]["detail"].startswith("did not match")
            run_id = run["id"]
        with launch(test_binary(), database) as base:
            stored = call(base, "/api/evals/runs/" + run_id)
            assert stored["results"] == run["results"]
    print(json.dumps({"evaluation_regex_dialects": "passed"}))


if __name__ == "__main__":
    main()
