import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from rades import context_packet as context


class ContextPacketTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.checkout = self.folder / "worktree"
        self.checkout.mkdir()
        self.content = "title\ncafé\nitem first\nitem second\nitem third\nseparator\nitem fourth\nitem fifth\n"
        (self.checkout / "notes.md").write_text(self.content, encoding="utf-8")
        (self.checkout / "relative.md").write_text("Reference only\n")
        (self.checkout / "opaque.bin").write_bytes(b"not text\0")
        (self.checkout / "private-shaped.md").write_text("-----BEGIN TEST PRIVATE KEY-----\nsynthetic example\n")
        (self.checkout / ".env.fixture").write_text("Reserved metadata filename\n")
        (self.checkout / "link.md").symlink_to("private-shaped.md")
        self.git("init", "-q")
        self.git("add", ".")
        self.commit()
        self.head = self.git("rev-parse", "HEAD")
        self.task = {
            "id": "RADES-PARALLEL-02", "objective": "Inspect the small context",
            "acceptance": ["Use the pinned source"], "after": ["RADES-PARALLEL-01"],
            "evidence": ["EVIDENCE-01"], "constraints": ["Do not edit the product"],
            "budget": {"context_bytes": 4096, "tokens": 2100, "model_calls": 2},
        }

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.checkout, text=True).strip()

    def commit(self):
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                 "-c", "commit.gpgsign=false", "commit", "-qm", "Context fixture")

    def request(self, *selections):
        return {"task": self.task, "selections": list(selections)}

    def test_uses_exact_commit_and_hashes_utf8_text_and_references(self):
        (self.checkout / "notes.md").write_text("Dirty version\n")
        selections = self.request({"path": "notes.md", "start": 2, "end": 3}, {"path": "relative.md"})
        packet = context.build_packet(self.checkout, self.head, selections, ("notes.md", "relative.md"))
        self.assertEqual(packet["head"], self.head)
        self.assertEqual(packet["task"], self.task)
        self.assertTrue(packet["source_is_data"])
        entry, reference = packet["files"]
        excerpt = "café\nitem first\n"
        self.assertEqual(entry["blob"], self.git("rev-parse", "HEAD:notes.md"))
        self.assertEqual(entry["sha256"], hashlib.sha256(self.content.encode()).hexdigest())
        self.assertEqual(entry["excerpts"], [
            {"start": 2, "end": 3, "sha256": hashlib.sha256(excerpt.encode()).hexdigest(), "text": excerpt},
        ])
        self.assertEqual(reference["excerpts"], [])
        self.assertNotIn(b"Reference only", context.packet_bytes(packet))
        self.assertNotIn(b"Dirty version", context.packet_bytes(packet))
        self.assertLessEqual(len(context.packet_bytes(packet)), 4096)

    def test_literal_selection_merges_overlapping_regions_and_counts_cap(self):
        request = self.request({"path": "notes.md", "needle": "item", "radius": 1})
        packet = context.build_packet(self.checkout, self.head, request, ["notes.md"])
        entry = packet["files"][0]
        self.assertEqual((entry["matches"], entry["selected_matches"]), (5, 4))
        self.assertEqual([(item["start"], item["end"]) for item in entry["excerpts"]], [(2, 8)])
        self.assertEqual(packet, context.build_packet(self.checkout, self.head, request, ["notes.md"]))

    def test_requires_an_explicitly_allowed_regular_committed_file(self):
        (self.checkout / "untracked.md").write_text("untracked")
        for path, approved in [
            ("notes.md", ["relative.md"]), ("link.md", ["link.md"]), ("opaque.bin", ["opaque.bin"]),
            (".env.fixture", [".env.fixture"]), ("untracked.md", ["untracked.md"]), ("../notes.md", ["../notes.md"]),
            ("../.git/config", ["../.git/config"]), ("notes.*", ["notes.*"]), ("/notes.md", ["/notes.md"]),
        ]:
            with self.subTest(path=path), self.assertRaises(ValueError):
                context.build_packet(self.checkout, self.head, self.request({"path": path}), approved)

        for sha in ("HEAD", self.head[:12], self.git("rev-parse", "HEAD:notes.md")):
            with self.subTest(sha=sha), self.assertRaisesRegex(ValueError, "exact locally available commit"):
                context.build_packet(self.checkout, sha, self.request({"path": "notes.md"}), ["notes.md"])

    def test_refuses_known_secret_shapes_even_outside_the_selected_lines(self):
        request = self.request({"path": "private-shaped.md", "start": 2, "end": 2})
        with self.assertRaisesRegex(ValueError, "recognizable credential"):
            context.build_packet(self.checkout, self.head, request, ["private-shaped.md"])

    def test_forces_byte_budget_over_utf8_and_refuses_large_sources_before_reading(self):
        request = self.request({"path": "notes.md", "start": 1, "end": 8})
        allowed = ["notes.md"]
        packet = context.build_packet(self.checkout, self.head, request, allowed)
        self.task["budget"]["context_bytes"] = len(context.packet_bytes(packet))
        packet = context.build_packet(self.checkout, self.head, request, allowed)
        self.task["budget"]["context_bytes"] = len(context.packet_bytes(packet)) - 1
        with self.assertRaisesRegex(ValueError, "byte budget"):
            context.build_packet(self.checkout, self.head, request, allowed)
        with patch.object(context, "MAX_SOURCE_BYTES", 10), patch.object(context, "_git", wraps=context._git) as git:
            with self.assertRaisesRegex(ValueError, "source.*read limit"):
                context.build_packet(self.checkout, self.head, request, allowed)
            self.assertFalse(any(call.args[1:3] == ("cat-file", "blob") for call in git.call_args_list))

    def test_cli_reads_a_regular_task_record_and_emits_no_packet_on_refusal(self):
        request = self.folder / "request.json"
        request.write_text(json.dumps(self.request({"path": "notes.md", "needle": "café", "radius": 0})))
        command = [sys.executable, "-B", "-m", "rades.context_packet", "--sha", self.head]
        environment = {**os.environ, "PYTHONPATH": str(Path(context.__file__).resolve().parent.parent)}

        def run(source, allowed):
            return subprocess.run(
                [*command, "--request", str(source), "--allow", allowed],
                cwd=self.checkout, env=environment, capture_output=True, timeout=10,
            )

        accepted = run(request, "notes.md")
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertEqual(json.loads(accepted.stdout)["files"][0]["excerpts"][0]["text"], "café\n")
        self.assertLessEqual(len(accepted.stdout), 4096)
        self.assertEqual(run(request, "relative.md").stdout, b"")
        link = self.folder / "linked-request.json"
        link.symlink_to(request)
        refused = run(link, "notes.md")
        self.assertEqual(refused.returncode, 2)
        self.assertEqual(refused.stdout, b"")


if __name__ == "__main__":
    unittest.main()
