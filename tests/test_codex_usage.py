from contextlib import closing
from pathlib import Path
import json
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from rades import codex_usage, parallel


def totals(inputs, outputs):
    return {
        "inputTokens": inputs, "outputTokens": outputs, "cachedInputTokens": 0,
        "reasoningOutputTokens": 0, "totalTokens": inputs + outputs,
    }


def sample(binding):
    thread, turn = "fixture-thread", "fixture-turn"
    update = "thread/tokenUsage/updated"
    return {
        "binding": binding,
        "baseline": {"threadId": thread, "total": totals(30, 5)},
        "turn_id": turn,
        "notifications": [
            {"method": update, "params": {
                "threadId": thread, "turnId": turn, "tokenUsage": {"total": totals(50, 8)},
            }},
            {"method": update, "params": {
                "threadId": thread, "turnId": turn, "tokenUsage": {"total": totals(70, 10)},
            }},
            {"method": "turn/completed", "params": {
                "threadId": thread, "turn": {"id": turn, "status": "completed"},
            }},
        ],
        "calls": {"threadId": thread, "turnId": turn, "model_calls": 3},
    }


class CodexUsageTest(unittest.TestCase):
    binding = {"id": "A", "worker": "worker-a", "fence": 1}

    def test_uses_cumulative_delta_and_independent_call_count(self):
        evidence = sample(self.binding)
        observation = codex_usage.observation(evidence, self.binding)
        self.assertEqual(observation["tokens"], 45)
        self.assertEqual(observation["model_calls"], 3)
        evidence["notifications"].insert(0, evidence["notifications"][0])
        self.assertEqual(codex_usage.observation(evidence, self.binding), observation)

    def test_rejects_unbound_interrupted_or_incomplete_records(self):
        mutations = (
            lambda e: e["binding"].update(fence=2),
            lambda e: e["calls"].pop("model_calls"),
            lambda e: e["calls"].update(turnId="other"),
            lambda e: e["notifications"].pop(),
            lambda e: e["notifications"][-1]["params"]["turn"].update(status="interrupted"),
            lambda e: e["notifications"][0]["params"].update(threadId="other"),
            lambda e: e["notifications"][1]["params"]["tokenUsage"].update(total=totals(49, 8)),
            lambda e: e["notifications"][-1]["params"]["turn"].update(items=["private fixture"]),
        )
        for mutate in mutations:
            evidence = sample(self.binding.copy())
            mutate(evidence)
            with self.subTest(mutate=mutate), self.assertRaises(ValueError):
                codex_usage.observation(evidence, self.binding)

    def test_limit_and_duplicate_json_fields(self):
        with TemporaryDirectory() as folder:
            path = Path(folder) / "usage.json"
            path.write_text('{"turn_id":"one","turn_id":"two"}')
            path.chmod(0o600)
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                codex_usage.load(path)
            path.write_text(" " * (codex_usage.MAX_BYTES + 1))
            with self.assertRaisesRegex(ValueError, "input limit"):
                codex_usage.load(path)

    def test_cli_replays_idempotently_and_turn_cannot_settle_another_fence(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            path = root / "r.sqlite"
            plan = {
                "objective": "Usage fixture", "mode": "parallel", "workers": 1,
                "budget": {"tokens": 200, "model_calls": 10},
                "tasks": [{
                    "id": task, "title": task, "role": "fixture", "acceptance": "Checked",
                    "priority": 1, "after": [], "paths": [f"fixture/{task}"],
                    "budget": {"tokens": 80, "model_calls": 4},
                } for task in ("A", "B")],
            }
            parallel.initialize(path, plan)
            evidence_path = root / "usage.json"

            def cli(lease):
                return subprocess.run(
                    [sys.executable, "-B", "-m", "rades.parallel", "--db", str(path),
                     "reconcile-codex", str(evidence_path), "--lease-file", str(lease)],
                    capture_output=True, text=True, timeout=10, check=False,
                )

            def complete(worker):
                lease = root / worker
                claim = parallel.claim(path, worker, "Fixture", 30, lease)
                parallel.settle(path, lease, "done", "Fixture evidence")
                evidence_path.write_text(json.dumps(sample({key: claim[key] for key in self.binding})))
                evidence_path.chmod(0o600)
                return lease

            first = complete("worker-a")
            for recorded in (True, False):
                result = cli(first)
                self.assertEqual(result.returncode, 0, result.stderr)
                report = json.loads(result.stdout)
                self.assertEqual(report["recorded"], recorded)
                self.assertEqual(report["budget"]["confirmed"], {"tokens": 45, "model_calls": 3})
                self.assertNotIn("fixture-thread", result.stdout)
            second = complete("worker-b")
            result = cli(second)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("different fence", result.stderr)
            with closing(sqlite3.connect(path)) as db:
                self.assertEqual(db.execute(
                    "SELECT count(*) FROM parallel_budget_reservation WHERE observed_tokens IS NOT NULL"
                ).fetchone()[0], 1)
