"""ACP lifecycle tests with synthetic control files and real launcher processes."""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from integrations import acp_supervision as supervisor


class AcpSupervisionTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="reddington-acp-supervision-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.groups = self.root / "groups"
        self.state = self.root / "state"
        self.scratch = self.root / "scratch"
        for directory in (self.groups, self.state, self.scratch):
            directory.mkdir(mode=0o700)
        self.journal = self.state / "reservation.json"

    def kernel_fixture(self):
        """Use regular files to model the controller, only inside this test."""
        real_mkdir = Path.mkdir
        real_rmdir = Path.rmdir

        def mkdir(path, *args, **kwargs):
            real_mkdir(path, *args, **kwargs)
            if path.parent == self.groups:
                for name in (*supervisor.LIMITS, "cgroup.procs", "cgroup.kill"):
                    (path / name).touch()
                (path / "cgroup.events").write_text("populated 0\nfrozen 0\n")

        def rmdir(path):
            if path.parent == self.groups:
                assert (path / "cgroup.kill").read_text() == "1"
                assert supervisor.tree_empty(path)
                for file in path.iterdir():
                    file.unlink()
            real_rmdir(path)

        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(supervisor, "check_delegation"))
        stack.enter_context(patch.object(supervisor, "check_storage"))
        stack.enter_context(patch.object(Path, "mkdir", mkdir))
        stack.enter_context(patch.object(Path, "rmdir", rmdir))

    def reserve(self):
        return supervisor.reserve(self.groups, self.state, self.scratch)

    def test_operator_preflight_denies_non_cgroup_path_without_a_reservation(self):
        result = subprocess.run([
            sys.executable, "-m", "integrations.acp_supervision", "--check-cgroup", str(self.groups),
        ], capture_output=True, text=True, check=False, timeout=4)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(result.stdout), {"status": "unavailable", "code": "cgroup_scope"})
        self.assertFalse(result.stderr)
        self.assertEqual(list(self.groups.iterdir()), [])
        self.assertFalse(self.journal.exists())

    def test_storage_requires_private_paths_and_independent_quota(self):
        with self.assertRaisesRegex(supervisor.Unavailable, "separate_storage_required"):
            supervisor.check_storage(self.state, self.state)
        self.scratch.chmod(0o755)
        with self.assertRaisesRegex(supervisor.Unavailable, "private_directory_required"):
            supervisor.check_storage(self.state, self.scratch)
        self.scratch.chmod(0o700)
        with patch.object(os, "statvfs") as mount:
            mount.return_value.f_blocks = 64 * 1024
            mount.return_value.f_frsize = 4096
            mount.return_value.f_flag = 0
            with self.assertRaisesRegex(supervisor.Unavailable, "scratch_quota_required"):
                supervisor.check_storage(self.state, self.scratch)

    def test_applies_limits_before_launch_and_does_not_pass_the_control_descriptor(self):
        self.kernel_fixture()
        with self.reserve() as attempt:
            expected = json.loads(self.journal.read_bytes())
            self.assertEqual(expected["attempt"], attempt.group.name)
            self.assertEqual(attempt.profile.stat().st_mode & 0o777, 0o700)
            for name, value in supervisor.LIMITS.items():
                self.assertEqual((attempt.group / name).read_text(), value)
            target = (
                "import os, pathlib, sys; "
                "assert pathlib.Path(sys.argv[1]).read_text() == str(os.getpid()); "
                "fds = [os.readlink(p) for p in pathlib.Path('/proc/self/fd').iterdir() if p.is_symlink() and p.exists()]; "
                "assert all(not path.endswith('/cgroup.procs') for path in fds); "
                "print('joined')"
            )
            child = attempt.spawn(
                [sys.executable, "-c", target, str(attempt.group / "cgroup.procs")],
                stdout=subprocess.PIPE,
            )
            self.assertEqual(child.communicate(timeout=3)[0], b"joined\n")
            self.assertEqual(child.returncode, 0)
        self.assertFalse(attempt.group.exists())
        self.assertFalse(attempt.profile.exists())
        self.assertFalse(self.journal.exists())

    def test_target_never_runs_if_membership_cannot_be_written(self):
        control = self.root / "read-only-control"
        control.touch()
        marker = self.scratch / "unadmitted-target"
        with control.open("rb", buffering=0) as file:
            result = subprocess.run([
                sys.executable, str(Path(supervisor.__file__).resolve()), "--join",
                str(file.fileno()), str(os.getpid()), sys.executable,
                "-c", "from pathlib import Path; import sys; Path(sys.argv[1]).touch()", str(marker),
            ], pass_fds=(file.fileno(),), check=False, timeout=3)
        self.assertEqual(result.returncode, 1)
        self.assertFalse(marker.exists())

    def test_fences_concurrent_reservation_kills_child_and_releases_after_cleanup(self):
        self.kernel_fixture()
        with self.reserve() as attempt:
            child = attempt.spawn([sys.executable, "-c", "import time; time.sleep(30)"])
            (attempt.profile / "private").write_text("fixture")
            with self.assertRaisesRegex(supervisor.Unavailable, "slot_busy"):
                with self.reserve():
                    self.fail("a second supervisor obtained the slot")
            self.assertTrue(self.journal.exists())
        self.assertIsNotNone(child.poll())
        self.assertFalse(self.journal.exists())
        self.assertFalse(attempt.profile.exists())
        with self.reserve() as next_attempt:
            self.assertNotEqual(next_attempt.group, attempt.group)

    def test_incomplete_cleanup_retains_record_and_blocks_reuse_until_reconciled(self):
        self.kernel_fixture()
        with patch.object(supervisor, "CLEANUP_SECONDS", .05):
            with self.assertRaisesRegex(supervisor.Unavailable, "cleanup_timeout"):
                with self.reserve() as attempt:
                    (attempt.group / "cgroup.events").write_text("populated 1\n")
            self.assertTrue(self.journal.exists())
            self.assertTrue(attempt.profile.exists())
            with self.assertRaisesRegex(supervisor.Unavailable, "cleanup_timeout"):
                with self.reserve():
                    self.fail("a populated cgroup was not fenced")
        (attempt.group / "cgroup.events").write_text("populated 0\n")
        with self.reserve() as new:
            self.assertFalse(attempt.group.exists())
            self.assertFalse(attempt.profile.exists())
            self.assertNotEqual(attempt.group, new.group)

    def test_corrupt_or_foreign_reservation_stays_quarantined(self):
        self.kernel_fixture()
        name = "reddington-acp-" + "0" * 32
        external = self.root / "unrelated"
        external.mkdir()
        self.journal.write_text(json.dumps({
            "attempt": name, "group_parent": str(external), "scratch": str(self.scratch),
        }))
        with self.assertRaisesRegex(supervisor.Unavailable, "reservation_unverified"):
            with self.reserve():
                self.fail("a foreign reservation was accepted")
        self.assertTrue(external.exists())
        self.assertTrue(self.journal.exists())

    def test_no_slot_release_when_private_tree_is_a_symlink(self):
        self.kernel_fixture()
        external = self.root / "unrelated"
        external.mkdir()
        with self.assertRaisesRegex(supervisor.Unavailable, "cleanup_unverified"):
            with self.reserve() as attempt:
                attempt.profile.rmdir()
                attempt.profile.symlink_to(external, target_is_directory=True)
        self.assertTrue(self.journal.exists())
        self.assertTrue(external.exists())


if __name__ == "__main__":
    unittest.main()
