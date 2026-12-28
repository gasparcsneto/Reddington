"""Check that the legacy panels are reachable only for an authenticated Studio owner."""
import hashlib
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from mcp_catalog_smoke import snapshot_bytes
from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import new_member

ROOT = Path(__file__).resolve().parents[1]
AUDIT = ROOT / "tests/e2e/phase187_operator_panels.cjs"
LEGACY = ("/api/mcp/workflow", "/api/mcp/catalog", "/api/mcp/pure",
          "/api/skills/revisions", "/api/workflow-schedules", "/api/workflow-webhook-mode", "/api/workflow-webhooks")


def main():
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "auth.json"
        profile_tokens = auth_file(authority)
        records = [record for record in json.loads(authority.read_text())
                   if record["id"] == "alpha"]
        tokens = {"alpha": profile_tokens["alpha"]}
        binary = test_binary()
        for name, role in (("olga", "owner"), ("edu", "editor"), ("vera", "viewer")):
            entry, tokens[name] = new_member(binary, name, role)
            records.append(entry)
        authority.write_text(json.dumps(records))
        snapshot = root / "catalog.json"
        data = snapshot_bytes(False)
        snapshot.write_bytes(data)
        pin = hashlib.sha256(data).hexdigest()
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority),
                          REDDINGTON_MCP_CATALOG=str(snapshot),
                          REDDINGTON_MCP_CATALOG_SHA256=pin,
                          REDDINGTON_MCP_PREVIEW_ROOT=str(ROOT),
                          REDDINGTON_WORKFLOW_WEBHOOKS="local")
        with launch(binary, root / "studio.sqlite", worker_mode="external") as base:
            owner = signin(base, "olga", tokens["olga"])
            assert call(base, "/api/mcp/catalog", token=owner)["sha256"] == pin
            assert call(base, "/api/mcp/pure", token=owner)["tool"]
            for name in ("edu", "vera", "alpha"):
                member = signin(base, name, tokens[name])
                for path in LEGACY:
                    call(base, path, token=member, status=403)
            config = json.dumps({"base": base, "tokens": tokens, "pin": pin,
                                 "legacy": LEGACY})
            subprocess.run(["node", str(AUDIT)], check=True,
                           env={**os.environ, "REDDINGTON_OPERATOR_E2E": config},
                           timeout=120)
    print("phase 187 authenticated owner panels smoke passed")


if __name__ == "__main__":
    main()
