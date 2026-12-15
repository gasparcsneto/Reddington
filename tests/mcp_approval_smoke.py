"""Exercise authenticated receipts with a fixture subprocess or real Bubblewrap."""

import argparse
import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

APPROVALS = "/api/mcp/pure/approvals"
TOOL = "fixture.text_preview"
SCHEMA = "9bf7d039d93cdbb63b08afab8840f576bebcf2a934776ad6432ea04f65832f45"


def test_bridge(root):
    package = root / "integrations"
    package.mkdir(parents=True)
    (package / "mcp_pure.py").write_text(
        "import json,sys\n"
        "assert sys.argv[1:] == ['--tool','fixture.text_preview','--arguments','-']\n"
        "args = json.load(sys.stdin)\n"
        "text, limit = args['text'], args['limit']\n"
        "if text == 'fail preview':\n    sys.exit(1)\n"
        "print(json.dumps({'tool':'fixture.text_preview','protocol':'2025-11-25',"
        f"'schema_sha256':'{SCHEMA}',"
        "'result': {'preview': text[:limit], 'truncated': len(text) > limit}}))\n"
    )
    return root


def approve(base, operator, arguments, schema=SCHEMA, status=201):
    return call(base, APPROVALS, token=operator, method="POST", status=status, payload={
        "tool": TOOL, "schema_sha256": schema, "arguments": arguments,
    })


def exercise(base, tokens, sandbox):
    arguments = {"text": "áβ💡ok", "limit": 3}
    call(base, "/api/mcp/pure", status=401)
    call(base, APPROVALS, method="POST", payload={}, status=401)
    operator = signin(base, "operator", tokens["operator"])
    profile = signin(base, "alpha", tokens["alpha"])
    call(base, "/api/mcp/pure", token=profile, status=403)
    assert call(base, "/api/mcp/pure", token=operator) == {
        "tool": TOOL, "protocol": "2025-11-25", "schema_sha256": SCHEMA,
        "max_text_chars": 1024, "max_limit": 80,
    }
    approve(base, profile, arguments, status=403)
    approve(base, operator, arguments, schema="a" * 64, status=409)
    receipt = approve(base, operator, arguments)
    assert receipt["operator"] == "operator" and receipt["tool"] == TOOL
    assert receipt["schema_sha256"] == SCHEMA and receipt["consumed_ms"] is None
    assert receipt["arguments_sha256"] == hashlib.sha256(
        json.dumps(arguments, ensure_ascii=False, separators=(",", ":")).encode(),
    ).hexdigest()
    assert arguments["text"] not in json.dumps(receipt, ensure_ascii=False)
    url = APPROVALS + "/" + receipt["id"]
    call(base, url, token=profile, status=403)
    call(base, url + "/invoke", token=operator, method="POST", payload={**arguments, "limit": 2}, status=409)
    assert call(base, url, token=operator)["consumed_ms"] is None
    successful = call(base, url + "/invoke", token=operator, method="POST", payload={"limit": 3, "text": "áβ💡ok"})
    assert successful["result"] == {"preview": "áβ💡", "truncated": True}
    assert successful["receipt"]["outcome"] == "confirmed"
    assert successful["receipt"]["consumed_ms"] is not None
    call(base, url + "/invoke", token=operator, method="POST", payload=arguments, status=409)

    if not sandbox:
        failing = {"text": "fail preview", "limit": 3}
        failed_url = f"{APPROVALS}/{approve(base, operator, failing)['id']}/invoke"
        failed = call(base, failed_url, token=operator, method="POST", payload=failing, status=502)
        assert failed["receipt"]["consumed_ms"] is not None and failed["receipt"]["outcome"] == "failed"
        call(base, failed_url, token=operator, method="POST", payload=failing, status=409)

    spare = approve(base, operator, arguments)
    call(base, "/api/session", token=operator, method="DELETE")
    operator = signin(base, "operator", tokens["operator"])
    spare_url = f"{APPROVALS}/{spare['id']}"
    call(base, spare_url, token=operator, status=404)
    call(base, spare_url + "/invoke", token=operator, method="POST", payload=arguments, status=404)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sandbox", action="store_true", help="Run the bundled Bubblewrap peer")
    options = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-mcp-approval-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        bridge = Path(__file__).resolve().parents[1] if options.sandbox else test_bridge(root / "bridge")
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_PREVIEW_ROOT=str(bridge))
        with launch(test_binary(), root / "db.sqlite") as base:
            exercise(base, tokens, options.sandbox)

        os.environ.pop("REDDINGTON_MCP_PREVIEW_ROOT")
        with launch(test_binary(), root / "disabled.sqlite") as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, "/api/mcp/pure", token=operator) is None
            approve(base, operator, {"text": "fixture", "limit": 1}, status=403)
    print("MCP approval smoke passed: session scope, bound arguments, fixture output and single use.")


if __name__ == "__main__":
    main()
