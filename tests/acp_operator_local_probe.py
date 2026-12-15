"""Opt-in fixture for the actual operator turn, with isolated pinned local peers."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory, TemporaryFile

from hermes_acp_local_probe import HERMES_ARCHIVE_SHA, HERMES_SHA, PROMPT
from llama_fixture import PIN, pinned_model, sha256

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from integrations.acp_manifest import Bundle
from integrations.acp_operator import run_turn


class LocalFixture:
    """Track real children for this test only. Production has no fixture switch."""

    def __init__(self, profile):
        self.profile = profile
        self.children = []
        profile.mkdir(mode=0o700)

    def spawn(self, command, *, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
        child = subprocess.Popen(
            command, stdin=stdin, stdout=stdout, stderr=subprocess.DEVNULL, cwd=self.profile,
            env={"PATH": "/usr/bin:/bin"}, start_new_session=True, bufsize=0,
        )
        self.children.append(child)
        return child

    def close(self):
        for child in self.children:
            if child.poll() is None:
                child.kill()
        for child in self.children:
            for stream in (child.stdin, child.stdout):
                if stream:
                    stream.close()
            child.wait(timeout=3)


def stage(root):
    archive = Path(os.environ["REDDINGTON_TEST_HERMES_ARCHIVE"]).resolve(strict=True)
    venv = Path(os.environ["REDDINGTON_TEST_HERMES_VENV"]).resolve(strict=True)
    python = (venv / "bin/python").resolve(strict=True).parent.parent
    assert sha256(archive) == HERMES_ARCHIVE_SHA
    with tarfile.open(archive, "r:gz") as source:
        source.extractall(root, filter="data")
    (root / f"hermes-agent-{HERMES_SHA}").rename(root / "hermes")
    program, weights = pinned_model(root)
    program.parent.rename(root / "model")
    shutil.copyfile(weights, root / "model/model.gguf")
    shutil.copytree(python, root / "python", symlinks=True)
    local = root / "venv"
    shutil.copytree(venv, local, symlinks=True)
    (local / "bin/python").unlink()
    shutil.copy2(python / "bin/python3.14", local / "bin/python")
    (local / "pyvenv.cfg").write_text(f"home = {root / 'python/bin'}\ninclude-system-site-packages = false\n")


def main():
    evidence = json.loads((ROOT / "docs/phase-1/evidence/hermes-acp-broker-real.json").read_text())
    with TemporaryDirectory(prefix="reddington-op-acp-") as directory:
        root = Path(directory)
        bundle = root / "bundle"
        bundle.mkdir()
        stage(bundle)
        attempt = LocalFixture(root / "attempt")
        events = []
        with TemporaryFile() as prompt:
            prompt.write(PROMPT.encode())
            prompt.seek(0)
            try:
                result = run_turn(attempt, Bundle(bundle, evidence["policy"], "synthetic-fixture"),
                                  prompt, events.append)
            finally:
                attempt.close()
        assert events[0] == {"type": "ready"} and result["reason"] == "end_turn"
        assert all(event["type"] == "text" for event in events[1:])
        assert not (attempt.profile / "f/broker.sock").exists()
        assert result["usage"] and len(events) > 2
        print(json.dumps({
            "scope": "actual operator turn composition using a test process launcher",
            "sealed_bundle_preflight_exercised": False, "delegated_cgroup_enforced": False,
            "hermes_sha": HERMES_SHA, "llama_archive_sha256": PIN["llama_archive_sha256"],
            "weights_sha256": PIN["weights_sha256"], "text_chunks": len(events) - 1,
            "reason": result["reason"], "broker_usage": result["usage"], "broker_socket_removed": True,
        }, indent=2))


if __name__ == "__main__":
    main()
