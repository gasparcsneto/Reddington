"""Offline checks for the licensed Phase 1 dependency scope."""
import csv
import hashlib
import json
import tomllib
from pathlib import Path
import unittest

from rades.ledger import validate_plan

ROOT = Path(__file__).resolve().parents[1]


class ReadinessTest(unittest.TestCase):
    def test_official_apache_license_and_notices(self):
        self.assertEqual(hashlib.sha256((ROOT / "LICENSE").read_bytes()).hexdigest(),
                         "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30")
        self.assertTrue((ROOT / "NOTICE").is_file())
        with (ROOT / "audit/licensing/f1-dependencies.csv").open(newline="") as data:
            deps = list(csv.DictReader(data))
        self.assertEqual(len(deps), 59)
        self.assertEqual(sum(row["escopo"].startswith("linux") for row in deps), 56)
        for dep in deps:
            self.assertRegex(dep["sha256_distribuicao"], "^[a-f0-9]{64}$")
            self.assertTrue(dep["arquivos_termos"])

    def test_cargo_lock_stays_within_audited_dependency_inventory(self):
        lockfile = ROOT / "Cargo.lock"
        if not lockfile.is_file():
            self.skipTest("Phase 0 checkpoint has no product lockfile")
        lock = tomllib.loads(lockfile.read_text())
        actual = {(p["name"], p["version"], p["checksum"])
                  for p in lock["package"] if p.get("source")}
        audited = set()
        for name in ("f1-dependencies.csv", "identity-dependencies.csv",
                     "postgres-experimental-dependencies.csv"):
            with (ROOT / "audit/licensing" / name).open(newline="") as data:
                audited.update((r["nome"], r["versao"], r["sha256_distribuicao"]) for r in csv.DictReader(data))
        self.assertEqual(actual, audited)

    def test_successor_plan_has_qualified_gate(self):
        plan = json.loads((ROOT / "docs/rades/continuity-004-plan.json").read_text())
        validate_plan(plan)
        parents = {row["id"]: row["after"] for row in plan["tasks"]}
        self.assertIn("C4-QUALIFY", parents["F1-CORE"])
        self.assertIn("C4-LICENSE", parents["C4-QUALIFY"])
        self.assertIn("C3-SPEC", parents["C4-QUALIFY"])
