"""Bounded OpenAPI YAML subset: literal block markers are not YAML aliases."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call


SPEC = """openapi: 3.0.0
info:
  title: Phase 182
  version: 1.0
servers:
  - url: https://example.test
paths:
  /items:
    get:
      operationId: listItems
      description: |
        * List items
        & include metadata
"""


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p182.sqlite") as base:
        path = "/api/integrations/import-spec"
        preview = call(base, path, method="POST", payload={"spec": SPEC, "save": False})
        operation = preview["operations"][0]
        assert operation["summary"] == "* List items\n& include metadata", operation
        assert operation["node"]["http"]["url"] == "https://example.test/items", operation
        for suffix, reason in [
            ("unused: &anchor value\n", "anchors and aliases"),
            ("unused:\n  - *alias\n", "anchors and aliases"),
            ("".join("  " * depth + "child:\n" for depth in range(70)), "nesting too deep"),
        ]:
            refused = call(base, path, method="POST", status=400, payload={"spec": SPEC + suffix})
            assert reason in refused["message"], refused
        assert not any(item["name"] == "Phase 182" for item in
                       call(base, "/api/integrations/packages")["packages"])
        again = call(base, path, method="POST", payload={"spec": SPEC, "save": False})
        assert again["operations"] == preview["operations"]
    print("phase 182 YAML block and depth smoke passed")


if __name__ == "__main__":
    main()
