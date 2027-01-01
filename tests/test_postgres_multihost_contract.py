"""Local checks for the opt-in two-host fixture without a tailnet account."""

from contextlib import contextmanager
import os
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch


DIRECTORY = Path(__file__).resolve().parent
ROOT = DIRECTORY.parent
sys.path.insert(0, str(DIRECTORY))
try:
    import postgres_multihost_smoke as lab
finally:
    sys.path.remove(str(DIRECTORY))


class PostgresMultihostContract(unittest.TestCase):
    def test_opt_in_workflow_pins_oidc_roles_and_exact_reviewed_sha(self):
        config = (ROOT / ".github/workflows/rades-postgres-multihost.yml").read_text()
        self.assertIn("RADES_PG_TAILNET_APPROVED_SHA == github.sha", config)
        self.assertIn("github.actor == 'gasparcsneto'", config)
        self.assertIn("branches: [test/rades-postgres-multihost-execution]", config)
        self.assertIn("role: [db, worker]", config)
        self.assertIn("id-token: write", config)
        self.assertIn("environment: rades-pg-${{ matrix.role }}", config)
        self.assertIn("tailscale/github-action@064b10558093f38325e838ddea35486bdc6b1d5c", config)
        self.assertIn("624ea093d47d62cf56f17b8332d74b8decda4a1faa610ebc60a1de334b2b3dc9", config)
        self.assertIn("if: ${{ always() }}", config)
        self.assertIn("tailscale logout", config)
        for forbidden in ("oauth-secret:", "authkey:", "pull_request", "workflow_dispatch", "publish"):
            self.assertNotIn(forbidden, config)

    @patch.dict(os.environ, {"GITHUB_RUN_ID": "42", "GITHUB_RUN_ATTEMPT": "1"})
    def test_peer_must_match_run_tag_and_private_overlay_link(self):
        candidate = {"HostName": "rdd-pg-db-42-1", "Tags": ["tag:rades-pg-db"],
                     "TailscaleIPs": ["100.64.1.2", "fd7a:115c:a1e0::1"]}
        self.assertEqual(lab.private_address(candidate, "db"), "100.64.1.2")
        for changed in ({"TailscaleIPs": ["192.0.2.10"]}, {"TailscaleIPs": ["100.64.0.1", "100.64.0.2"]},
                        {"HostName": "rdd-pg-db-43-1"}, {"Tags": ["tag:rades-pg-db", "tag:another"]}):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                lab.private_address({**candidate, **changed}, "db")

    def test_no_same_boot_or_unbounded_certificate_reaches_disk(self):
        for parcel in ({"boot": "b" * 64, "ca": "b" * 9000}, {"boot": "a" * 64, "ca": ""}):
            with self.subTest(parcel_size=len(parcel["ca"])), self.assertRaises(ValueError):
                lab.trust_peer(None, parcel, "a" * 64)

    @patch.object(lab, "command", return_value=SimpleNamespace(returncode=0))
    def test_listener_filters_are_cleaned_up(self, command):
        with self.assertRaisesRegex(RuntimeError, "driver interrupted"):
            with lab.restrict_listeners("100.64.0.1", "100.64.0.2"):
                raise RuntimeError("driver interrupted")
        inserted = [c.args[5:6] + c.args[7:] for c in command.call_args_list if c.args[4] == "-I"]
        removed = [c.args[5:] for c in command.call_args_list if c.args[4] == "-D"]
        self.assertEqual(removed, list(reversed(inserted)))
        self.assertEqual(len(removed), 6)

    def test_peer_route_cleanup_is_scoped_and_validated(self):
        route = SimpleNamespace(stdout=b'[{"dev":"tailscale0"}]', returncode=0)
        free = SimpleNamespace(stdout=b'[]', returncode=0)
        absent = SimpleNamespace(stdout=b'', returncode=2)
        replies = [route, free, free, absent, free, route]
        with patch.object(lab, "command", side_effect=replies) as command:
            with self.assertRaisesRegex(RuntimeError, "driver interrupted"):
                with lab.suspend_private_database_route("100.64.0.1"):
                    raise RuntimeError("driver interrupted")
            action = ("priority", "5100", "to", "100.64.0.1/32", "unreachable")
            self.assertEqual(command.call_args_list[2].args, ("sudo", "ip", "-4", "rule", "add", *action))
            self.assertEqual(command.call_args_list[4].args, ("sudo", "ip", "-4", "rule", "del", *action))
        with patch.object(lab, "command") as command, self.assertRaises(RuntimeError):
            with lab.suspend_private_database_route("192.0.2.12"):
                self.fail("public route mutation")
        command.assert_not_called()

    @patch.dict(os.environ, {"GITHUB_RUN_ID": "42", "GITHUB_RUN_ATTEMPT": "1"})
    @patch.object(lab, "docker")
    def test_live_connection_sample_does_not_read_cgroup_files(self, docker):
        database = lab.Database(None, "100.64.0.1", "100.64.0.2")
        docker.return_value = SimpleNamespace(stdout=b"5\n")
        self.assertEqual(database.client_connections(), 5)
        docker.assert_called_once()
        self.assertIn("SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend'",
                      docker.call_args.args)

        docker.reset_mock()
        docker.side_effect = [SimpleNamespace(stdout=b"usage_usec 30\nsystem_usec 15\n"),
                              SimpleNamespace(stdout=b"256\n")]
        self.assertEqual(database.resource_counters(), {"cpu_us": 30, "memory_peak_bytes": 256})
        self.assertEqual([observed.args[-1] for observed in docker.call_args_list],
                         ["/sys/fs/cgroup/cpu.stat", "/sys/fs/cgroup/memory.peak"])

    def test_percentiles_use_observations_not_estimates(self):
        self.assertEqual(lab.quantiles([8, 3, 7, 4, 5]), {"p50": 5, "p95": 8})

    def test_paired_case_dispatch_is_fixed_and_route_restored_before_ack(self):
        worker = MagicMock(address="100.64.0.1")
        worker.result.return_value = {"route_error_ms": 6000}
        events = []

        @contextmanager
        def route(address):
            self.assertEqual(address, worker.address)
            events.append("blocked")
            yield
            events.append("restored")

        with patch.object(lab, "suspend_private_database_route", side_effect=route), patch.object(lab, "sleep"):
            self.assertEqual(lab.remote_case(worker, "h4", "cut", {"RUN": 5}), {"route_error_ms": 6000})
        self.assertEqual(events, ["blocked", "restored"])
        worker.held.assert_called_once_with("case-route", RUN=5)
        worker.root.__truediv__.assert_called_once_with("case-go")
        with self.assertRaises(KeyError):
            lab.remote_case(worker, "h4", "other", {})
        self.assertEqual(lab.signal_key({"case": "h4", "round": 2, "action": "stale"}), "h4-2-stale")


if __name__ == "__main__":
    unittest.main()
