"""Offline integrity checks for the published Continuity 002 evidence."""
import ast
import hashlib
import importlib.util
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / "audit/n8n/continuity-002"


class ContinuityEvidenceTest(unittest.TestCase):
    def test_evidence_cache(self):
        index = json.loads((LAB / "evidence-cache.json").read_text())
        self.assertRegex(index["n8n_source_sha"], r"^[a-f0-9]{40}$")
        self.assertRegex(index["n8n_linux_amd64_image_digest"], r"^sha256:[a-f0-9]{64}$")
        for relative, digest in index["files"].items():
            with self.subTest(path=relative):
                content = (ROOT / relative).read_bytes()
                self.assertEqual(hashlib.sha256(content).hexdigest(), digest)
                if relative.endswith(".py"):
                    ast.parse(content, filename=relative)

    def test_workflow_fixtures_have_valid_endpoints(self):
        spec = importlib.util.spec_from_file_location("c2_fixtures", LAB / "fixtures.py")
        fixtures = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(fixtures)
        workflows = [
            fixtures.scale(300), fixtures.branch_loop(), fixtures.error_workflow(),
            fixtures.subworkflow(), fixtures.parent_workflow("synthetic"), fixtures.queue_workflow()
        ]
        for workflow in workflows:
            with self.subTest(workflow=workflow["name"]):
                nodes = {node["name"] for node in workflow["nodes"]}
                self.assertEqual(len(nodes), len(workflow["nodes"]))
                for source, connection in workflow["connections"].items():
                    self.assertIn(source, nodes)
                    for output in connection["main"]:
                        self.assertTrue(all(target["node"] in nodes for target in output))

    def test_storage_benchmark_covers_each_mode_and_round(self):
        report = json.loads((LAB / "storage-results.json").read_text())["results"]
        self.assertEqual(len(report), 9)
        self.assertEqual({(row["round"], row["mode"]) for row in report},
                         {(r, mode) for r in (1, 2, 3) for mode in "ABC"})
        for row in report:
            self.assertEqual(row["jobs"], 200)
            self.assertLessEqual(row["p50_ms"], row["p95_ms"])
            self.assertLessEqual(row["p95_ms"], row["p99_ms"])
            self.assertEqual(row["recovery"]["conflicting_effects"], 0)
