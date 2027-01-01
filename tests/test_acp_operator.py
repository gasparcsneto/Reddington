"""Operator route, bundle pinning and completion gates."""

from contextlib import contextmanager, nullcontext, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile
from time import monotonic
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from integrations import acp_capsule, acp_manifest, acp_operator
from integrations.acp_supervision import Unavailable


POLICY = {"version": 1, "model_alias": "fixture", "build_info": "b7966-8872ad212",
          "context_tokens": 4096, "template_sha256": acp_manifest.CHAT_TEMPLATE}


class CapsuleProfileTests(unittest.TestCase):
    def test_capsule_starts_session_only_peer_with_explicitly_empty_toolsets(self):
        with TemporaryDirectory(prefix="reddington-acp-config-") as temporary:
            home = Path(temporary)
            front = SimpleNamespace(is_socket=lambda: True)
            with (patch.object(acp_capsule, "PEER_HOME", temporary),
                  patch.object(acp_capsule.socket, "if_nameindex", return_value=[(1, "lo")]),
                  patch.object(acp_capsule, "loopback_relay", return_value=nullcontext(8170)),
                  patch.object(acp_capsule, "CancelClient") as peer,
                  patch.object(acp_capsule, "event"), patch.object(acp_capsule, "prompt"),
                  patch.object(acp_capsule.sys, "stdin", SimpleNamespace(buffer=io.BytesIO(b'{"input":"Oi"}\n')))):
                acp_capsule.run(front, home / "src", home / "venv", "fixture", 4096)
            command = peer.call_args.args[0]
            self.assertIn("HERMES_SINGLE_QUERY_SESSION=1", command)
            self.assertEqual(command[-4:], [str(home / "venv/bin/python"), "-P", "-m", "acp_adapter.entry"])
            config = json.loads((home / "config.yaml").read_bytes())
            self.assertEqual(config["platform_toolsets"], {"acp": [], "cli": [], "local": [], "tui": []})
            self.assertEqual(config["mcp_servers"], {})
            self.assertEqual(config["agent"]["coding_context"], "off")
            self.assertEqual(config["model"]["base_url"], "http://127.0.0.1:8170/v1")


class BundleTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="reddington-op-manifest-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.bundle = self.root / "bundle"
        self.manifest = self.root / "manifest.json"
        self.hashes = {}
        for path in sorted(acp_manifest.REQUIRED):
            file = self.bundle / path
            file.parent.mkdir(parents=True, exist_ok=True)
            content = path
            if path == "venv/pyvenv.cfg":
                content = f"home = {self.bundle / 'python/bin'}\ninclude-system-site-packages = false\n"
            data = content.encode()
            file.write_bytes(data)
            file.chmod(0o700)
            self.hashes[path] = hashlib.sha256(data).hexdigest()
        self.value = {"version": 1, "hermes_commit": acp_manifest.HERMES_COMMIT,
                      "model_policy": POLICY, "files": self.hashes}
        for name, key in (("LLAMA_SHA", "model/llama-server"), ("WEIGHTS_SHA", "model/model.gguf")):
            pin = patch.object(acp_manifest, name, self.hashes[key])
            pin.start()
            self.addCleanup(pin.stop)

    def write_manifest(self):
        raw = json.dumps(self.value).encode()
        self.manifest.write_bytes(raw)
        return hashlib.sha256(raw).hexdigest()

    def sealed_mount(self):
        return patch.object(os, "statvfs", return_value=SimpleNamespace(f_flag=os.ST_RDONLY))

    def test_verified_inventory_accepts_expected_bundle_on_a_sealed_mount(self):
        digest = self.write_manifest()
        with self.sealed_mount():
            bundle = acp_manifest.load_bundle(self.bundle, self.manifest, digest)
        self.assertEqual(bundle, acp_manifest.Bundle(self.bundle, POLICY, digest))

    def test_manifest_rejects_wrong_digest_unqualified_peer_and_writable_source(self):
        digest = self.write_manifest()
        with self.assertRaisesRegex(Unavailable, "manifest_digest"):
            acp_manifest.load_bundle(self.bundle, self.manifest, "0" * 64)
        with patch.object(os, "statvfs", return_value=SimpleNamespace(f_flag=0)):
            with self.assertRaisesRegex(Unavailable, "bundle_writable"):
                acp_manifest.load_bundle(self.bundle, self.manifest, digest)
        self.value["model_policy"] = POLICY | {"context_tokens": 768}
        with self.assertRaisesRegex(Unavailable, "manifest_peer_unqualified"):
            acp_manifest.load_bundle(self.bundle, self.manifest, self.write_manifest())

    def test_rejects_extra_files_symlinks_and_content_drift(self):
        digest = self.write_manifest()
        extra = self.bundle / "hermes/extra"
        with self.sealed_mount():
            extra.touch()
            with self.assertRaisesRegex(Unavailable, "bundle_inventory"):
                acp_manifest.load_bundle(self.bundle, self.manifest, digest)
            extra.unlink()
            extra.symlink_to(self.root)
            with self.assertRaisesRegex(Unavailable, "bundle_layout"):
                acp_manifest.load_bundle(self.bundle, self.manifest, digest)
            extra.unlink()
            (self.bundle / "hermes/acp_adapter/entry.py").write_text("drift")
            with self.assertRaisesRegex(Unavailable, "bundle_digest"):
                acp_manifest.load_bundle(self.bundle, self.manifest, digest)

    def test_manifest_cli_reports_its_scope_and_rejects_a_writable_bundle(self):
        digest = self.write_manifest()
        args = ["manifest", "--manifest", str(self.manifest), "--approved-sha256", digest]
        output = io.StringIO()
        with patch.object(sys, "argv", args), redirect_stdout(output):
            self.assertEqual(acp_manifest.main(), 0)
        self.assertEqual(json.loads(output.getvalue()), {
            "status": "passed", "scope": "manifest_only", "manifest_sha256": digest,
        })
        output = io.StringIO()
        with patch.object(sys, "argv", [*args, "--bundle", str(self.bundle)]), redirect_stdout(output):
            self.assertEqual(acp_manifest.main(), 1)
        self.assertEqual(json.loads(output.getvalue()), {
            "status": "unavailable", "scope": "sealed_bundle", "code": "bundle_writable",
        })
        self.hashes["hermes/../outside"] = "0" * 64
        args[-1] = self.write_manifest()
        output = io.StringIO()
        with patch.object(sys, "argv", args), redirect_stdout(output):
            self.assertEqual(acp_manifest.main(), 1)
        self.assertEqual(json.loads(output.getvalue()), {
            "status": "unavailable", "scope": "manifest_only", "code": "manifest_invalid",
        })


class OperatorTests(unittest.TestCase):
    @staticmethod
    def args(root):
        return ["--cgroup", str(root), "--state", str(root / "state"),
                "--scratch", str(root / "scratch"), "--bundle", str(root / "bundle"),
                "--manifest", str(root / "missing.json"), "--approved-sha256", "0" * 64]

    def test_cli_refuses_before_reading_prompt_if_cgroup_is_outside_delegation(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            command = [sys.executable, "-m", "integrations.acp_operator", *self.args(root)]
            with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
                try:
                    # Keep stdin open so an early prompt read would block the child.
                    self.assertEqual(child.wait(timeout=3), 1)
                    self.assertEqual(json.load(child.stdout), {"type": "error", "code": "cgroup_scope"})
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.wait(timeout=2)
            self.assertEqual(list(root.iterdir()), [])

    def test_cleanup_failure_suppresses_completed_terminal_event(self):
        @contextmanager
        def reservation(*_):
            yield object()
            raise Unavailable("cleanup_unverified")

        completed = {"type": "finished", "reason": "end_turn", "usage": None}
        output = io.StringIO()
        with (patch.object(sys, "argv", ["operator", *self.args(Path("/fixture"))]),
              patch.object(acp_operator, "preflight", return_value=object()),
              patch.object(acp_operator, "reserve", reservation),
              patch.object(acp_operator, "run_turn", return_value=completed),
              redirect_stdout(output)):
            self.assertEqual(acp_operator.main(), 1)
        self.assertEqual(json.loads(output.getvalue()), {"type": "error", "code": "cleanup_unverified"})

    def test_refuses_model_bundle_inside_a_mount_shared_with_hermes(self):
        args = SimpleNamespace(bundle=Path("/usr/local/operator-bundle"), state=Path("/var/state"),
                               scratch=Path("/run/slot"), cgroup=Path("/sys/fs/cgroup/operator"))
        with (patch.object(acp_operator, "check_delegation"),
              patch.object(acp_operator, "check_storage"),
              patch.object(os, "access", return_value=True),
              patch.object(acp_operator, "sandbox_command", return_value=["--ro-bind", "/usr", "/usr"]),
              patch.object(acp_operator, "load_bundle") as load):
            with self.assertRaisesRegex(Unavailable, "operator_mount_scope"):
                acp_operator.preflight(args)
            load.assert_not_called()

    def test_terminal_metrics_come_from_broker_and_must_fit_approved_budget(self):
        approved = acp_manifest.Bundle(Path("/fixture"), POLICY, "a" * 64)
        for usage in ({"prompt_tokens": 552, "completion_tokens": 8, "total_tokens": 560},
                      {"prompt_tokens": 552, "completion_tokens": 97, "total_tokens": 649}):
            with TemporaryFile() as output:
                output.write(json.dumps({"status": "succeeded", "finish_reason": "stop",
                                         "usage": usage}).encode() + b"\n")
                output.seek(0)
                broker = SimpleNamespace(stdout=output, wait=lambda **_: 0)
                if usage["completion_tokens"] == 8:
                    result = acp_operator.complete(broker, monotonic() + 3, "end_turn", approved)
                    self.assertEqual(result["usage"], usage)
                    self.assertEqual(result["manifest_sha256"], approved.digest)
                else:
                    with self.assertRaisesRegex(Unavailable, "operator_broker_completion"):
                        acp_operator.complete(broker, monotonic() + 3, "end_turn", approved)

    def test_interrupted_or_tool_shaped_worker_output_has_no_acceptance(self):
        for frames in ([{"type": "text", "text": "provisional"}], [{"type": "tool_call"}]):
            observed = []
            with self.assertRaisesRegex(Unavailable, "operator_protocol"):
                acp_operator.worker_result(iter(frames), observed.append)


if __name__ == "__main__":
    unittest.main()
