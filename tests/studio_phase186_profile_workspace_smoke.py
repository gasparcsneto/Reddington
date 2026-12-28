"""Real-browser regression for the private profile workspace after Studio redesign."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

AUDIT = Path(__file__).resolve().parent / "e2e" / "phase186_profile_workspace.cjs"


def main():
    with TemporaryDirectory() as folder:
        root = Path(folder)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(authority)}):
            with launch(test_binary(), root / "studio.sqlite", worker_mode="external") as base:
                alpha = signin(base, "alpha", tokens["alpha"])
                call(base, "/api/agents/beta/goals", token=alpha, status=403)
                call(base, "/api/workflows", token=alpha, status=403)
                config = json.dumps({"base": base, "tokens": tokens})
                subprocess.run(["node", str(AUDIT)], check=True,
                               env={**os.environ, "REDDINGTON_PROFILE_E2E": config}, timeout=90)
    print("phase 186 private profile workspace smoke passed")


if __name__ == "__main__":
    main()
