"""Verify the RADES comparison has explicit measurement boundaries."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

from rades import pilot_metrics


ROOT = Path(__file__).resolve().parents[1]
WORKLOAD = "a" * 64


def batch(mode, **values):
    return {"mode": mode, "workload_sha256": WORKLOAD, **values}


class PilotMetricsTests(unittest.TestCase):
    def measured_pair(self):
        sequential = batch(
            "sequential", completed_features=12, elapsed_ms=3_600_000,
            model_calls=6, ci_ms=2_000_000, reconciliation_ms=800_000,
            idle_ms=2_000_000, regressions=0, cpu_ms=7_200_000,
            tokens={"provider_reported": {"calls": 6, "tokens": 6000}},
        )
        parallel = batch(
            "parallel", completed_features=12, elapsed_ms=1_800_000, model_calls=4,
            conflicts=1, security_incidents=0, peak_rss_bytes=2_000_000_000,
            tokens={"provider_reported": {"calls": 4, "tokens": 4000}},
        )
        return sequential, parallel

    def test_compares_observed_integrations_time_and_measured_tokens(self):
        result = pilot_metrics.compare(*self.measured_pair())
        self.assertEqual(result["status"], "comparable")
        self.assertEqual(result["reasons"], [])
        self.assertEqual(result["sequential"]["features_per_hour"], 12)
        self.assertEqual(result["parallel"]["features_per_hour"], 24)
        self.assertEqual(result["sequential"]["measured_tokens_per_feature"], 500)
        self.assertEqual(result["parallel"]["features_per_million_measured_tokens"], 3000)
        self.assertEqual(result["parallel"]["tokens"]["unavailable_calls"], 0)
        self.assertEqual(result["parallel"]["conflicts"], 1)
        self.assertEqual(result["sequential"]["cpu_ms"], 7_200_000)
        self.assertIsNone(result["parallel"]["ci_ms"])
        self.assertEqual(result["parallel_over_sequential"], {
            "features_per_hour": 2.0,
            "features_per_million_measured_tokens": 1.5,
            "features_per_million_estimated_tokens": None,
        })

    def test_missing_and_mixed_observations_do_not_define_token_rates(self):
        sequential, parallel = self.measured_pair()
        sequential.pop("model_calls")
        parallel["tokens"] = {
            "provider_reported": {"calls": 1, "tokens": 350},
            "estimated": {"calls": 2, "tokens": 1500, "method": "character-count-v1"},
        }
        result = pilot_metrics.compare(sequential, parallel)
        self.assertEqual(result["status"], "inconclusive")
        self.assertEqual(result["reasons"], ["measured_token_efficiency_not_comparable"])
        self.assertIsNone(result["sequential"]["tokens"]["unavailable_calls"])
        self.assertIsNone(result["sequential"]["measured_tokens_per_feature"])
        self.assertEqual(result["parallel"]["tokens"]["unavailable_calls"], 1)
        self.assertEqual(result["parallel"]["tokens"]["provider_reported"]["tokens"], 350)
        self.assertEqual(result["parallel"]["tokens"]["estimated"]["tokens"], 1500)
        self.assertIsNone(result["parallel"]["measured_tokens_per_feature"])
        self.assertIsNone(result["parallel"]["estimated_tokens_per_feature"])
        self.assertEqual(result["parallel_over_sequential"]["features_per_hour"], 2.0)

    def test_estimation_rates_stay_separate_and_require_the_same_method_for_comparison(self):
        sequential, parallel = self.measured_pair()
        for current in (sequential, parallel):
            current["tokens"] = {
                "estimated": {"calls": current["model_calls"], "tokens": 6000, "method": "tokenizer-v1"},
            }
        result = pilot_metrics.compare(sequential, parallel)
        self.assertEqual(result["status"], "inconclusive")
        self.assertEqual(result["parallel"]["estimated_tokens_per_feature"], 500)
        self.assertEqual(result["parallel_over_sequential"]["features_per_million_estimated_tokens"], 1.0)
        self.assertIsNone(result["parallel_over_sequential"]["features_per_million_measured_tokens"])
        parallel["tokens"]["estimated"]["method"] = "tokenizer-v2"
        result = pilot_metrics.compare(sequential, parallel)
        self.assertIsNone(result["parallel_over_sequential"]["features_per_million_estimated_tokens"])

    def test_distinct_workloads_and_zero_denominators_are_not_comparable(self):
        sequential, parallel = self.measured_pair()
        parallel["workload_sha256"] = "b" * 64
        result = pilot_metrics.compare(sequential, parallel)
        self.assertEqual(result["reasons"], ["workloads_differ"])
        self.assertTrue(all(value is None for value in result["parallel_over_sequential"].values()))
        empty = batch("sequential", completed_features=0, elapsed_ms=0, model_calls=0,
                      tokens={"provider_reported": {"calls": 0, "tokens": 0}})
        result = pilot_metrics.compare(empty, batch("parallel"))
        self.assertIsNone(result["sequential"]["features_per_hour"])
        self.assertIsNone(result["sequential"]["measured_tokens_per_feature"])
        self.assertIsNone(result["sequential"]["features_per_million_measured_tokens"])
        self.assertIsNone(result["parallel"]["tokens"]["unavailable_calls"])

    def test_rejects_conflicting_observation_counts_and_invalid_records(self):
        valid = batch("sequential")
        rejected = (
            batch("parallel", model_calls=2, tokens={"provider_reported": {"calls": 3, "tokens": 0}}),
            batch("parallel", tokens={"provider_reported": {"calls": 0, "tokens": 100}}),
            batch("parallel", tokens={"estimated": {"calls": 2, "tokens": 100, "method": "bad/method"}}),
            batch("parallel", tokens={"estimated": {"calls": 2, "tokens": 100}}),
            batch("parallel", completed_features=True), batch("parallel", model_calls=-1),
            batch("parallel", elapsed_ms=10, ci_ms=11), batch("parallel", cpu_ms=10 ** 40),
            batch("parallel", workload_sha256="unverified"), batch("parallel", debug_payload="ignored"),
            batch("sequential"),
        )
        for record in rejected:
            with self.subTest(record=record), self.assertRaises(ValueError):
                pilot_metrics.compare(valid, record)

    def test_concurrency_cap_keeps_or_reduces_but_cannot_expand(self):
        self.assertEqual(pilot_metrics.recommend_concurrency(3), {"limit": 3, "reasons": []})
        result = pilot_metrics.recommend_concurrency(
            3, conflicts=1, pending_candidates=3, token_budget_overrun=True,
        )
        self.assertEqual(result, {
            "limit": 2, "reasons": ["conflicts", "integration_backlog", "token_budget_overrun"],
        })
        self.assertEqual(pilot_metrics.recommend_concurrency(2, security_incidents=1)["limit"], 1)
        self.assertEqual(pilot_metrics.recommend_concurrency(1, infrastructure_saturated=True)["limit"], 1)
        with self.assertRaises(ValueError):
            pilot_metrics.recommend_concurrency(5)
        with self.assertRaises(ValueError):
            pilot_metrics.recommend_concurrency(3, infrastructure_saturated=1)

    def test_cli_accepts_sanitized_pair_and_bounds_input(self):
        sequential, parallel = self.measured_pair()
        command = [sys.executable, "-B", "-m", "rades.pilot_metrics"]
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=True,
                                input=json.dumps({"sequential": sequential, "parallel": parallel}))
        self.assertEqual(json.loads(result.stdout)["status"], "comparable")
        oversized = subprocess.run(command, cwd=ROOT, capture_output=True, text=True,
                                   input=" " * (pilot_metrics.MAX_INPUT_BYTES + 1))
        self.assertEqual(oversized.returncode, 2)
        self.assertEqual(oversized.stdout, "")
        self.assertIn("input limit", oversized.stderr)
        duplicate = subprocess.run(command, cwd=ROOT, capture_output=True, text=True,
                                   input='{"sequential": {"elapsed_ms": 1, "elapsed_ms": 2}, "parallel": {}}')
        self.assertEqual(duplicate.returncode, 2)
        self.assertEqual(duplicate.stdout, "")
        self.assertIn("Duplicate field", duplicate.stderr)


if __name__ == "__main__":
    unittest.main()
