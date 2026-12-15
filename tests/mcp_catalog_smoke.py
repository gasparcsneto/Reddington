"""Check operator authorization, exact snapshot pinning and optional Studio rendering."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

ROOT = Path(__file__).resolve().parents[1]
CATALOG = "/api/mcp/catalog"


def snapshot_bytes(discover):
    if discover:
        fixture = ROOT / "tests/mcp_catalog_peer.py"
        return subprocess.check_output([
            sys.executable, "-m", "integrations.mcp",
            "--manifest", "tests/fixtures/mcp-catalog.json", "--allow", "text.preview",
            "--runtime", str(fixture), "--", "/usr/bin/python3", str(fixture),
        ], cwd=ROOT, timeout=12)

    manifest = json.loads((ROOT / "tests/fixtures/mcp-catalog.json").read_text())
    approved = next(tool for tool in manifest["tools"] if tool["name"] == "text.preview")
    return json.dumps({
        "peer": manifest["peer"], "protocol": manifest["protocol"],
        "tools": [{**approved, "permission": "catalog"}], "denied": 2,
    }).encode()


def assert_start_refused(binary, database, message):
    result = subprocess.run(
        [str(binary)], timeout=5, capture_output=True, text=True,
        env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(database)},
    )
    assert result.returncode != 0 and not result.stdout and message in result.stderr, result


def test_browser(base, tokens, snapshot):
    from playwright.sync_api import expect, sync_playwright

    with sync_playwright() as api:
        browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
        for width, height in ((1440, 900), (390, 844)):
            page = browser.new_page(viewport={"width": width, "height": height})
            failures = []
            page.on("pageerror", lambda error: failures.append(str(error)))
            page.goto(base)
            panel = page.locator("#mcp-catalog")
            expect(panel).to_be_hidden()
            page.get_by_label("Operator or profile ID").fill("operator")
            page.get_by_label("Access token").fill(tokens["operator"])
            page.get_by_role("button", name="Sign in", exact=True).click()
            expect(panel).to_be_visible()
            panel.locator("summary").click()
            expect(panel.locator("#mcp-protocol")).to_have_text(snapshot["catalog"]["protocol"])
            expect(panel.locator("#mcp-sha")).to_have_text(snapshot["sha256"])
            rows = panel.locator("#mcp-tools li")
            expect(rows).to_have_count(1)
            expect(rows.locator("strong")).to_have_text("text.preview")
            expect(rows.locator("code")).to_have_text(snapshot["catalog"]["tools"][0]["schema_sha256"])
            assert panel.get_by_role("button").count() == 0
            assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
            page.get_by_role("button", name="Sign out").click()
            expect(panel).to_be_hidden()
            expect(page.get_by_label("Access token")).to_be_visible()
            page.get_by_label("Operator or profile ID").fill("alpha")
            page.get_by_label("Access token").fill(tokens["alpha"])
            page.get_by_role("button", name="Sign in", exact=True).click()
            expect(page.locator("#status")).to_have_text("Signed in to profile alpha.")
            expect(panel).to_be_hidden()
            assert not failures, failures
            page.close()
        browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--discover", action="store_true", help="Use the real sandboxed discovery CLI")
    args = parser.parse_args()
    binary = test_binary()
    with TemporaryDirectory(prefix="reddington-mcp-catalog-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        database = root / "db.sqlite"
        auth = root / "auth.json"
        tokens = auth_file(auth)
        snapshot = root / "catalog.json"
        data = snapshot_bytes(args.discover)
        snapshot.write_bytes(data)
        pin = hashlib.sha256(data).hexdigest()
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_CATALOG=str(snapshot),
                          REDDINGTON_MCP_CATALOG_SHA256=pin)
        expected = {"sha256": pin, "catalog": json.loads(data)}
        with launch(binary, database) as base:
            call(base, CATALOG, status=401)
            profile = signin(base, "alpha", tokens["alpha"])
            call(base, CATALOG, token=profile, status=403)
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, CATALOG, token=operator) == expected
            call(base, CATALOG, token=operator, method="POST", payload={}, status=405)
            snapshot.write_bytes(data + b"\n")
            assert call(base, CATALOG, token=operator) == expected
            if args.browser:
                test_browser(base, tokens, expected)
        assert_start_refused(binary, database, "does not match its pinned SHA-256")
        snapshot.write_bytes(data)
        os.environ.pop("REDDINGTON_AUTH_FILE")
        assert_start_refused(binary, database, "requires operator authentication")
        os.environ.pop("REDDINGTON_MCP_CATALOG_SHA256")
        assert_start_refused(binary, database, "configure both the MCP catalog path and its SHA-256")
        os.environ.pop("REDDINGTON_MCP_CATALOG")
        with launch(binary, database) as base:
            call(base, CATALOG, status=401)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert call(base, CATALOG, token=operator) is None
    print("MCP catalog smoke passed: read-only access, scoped authorization and pinned snapshot integrity.")


if __name__ == "__main__":
    main()
