import copy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zipfile

from rades import hermes_acp_profile, hermes_approval, hermes_rebuild, hermes_sbom


class TextProfileTests(unittest.TestCase):
    @staticmethod
    def require(name, *, version=None, extras=(), marker=None):
        return SimpleNamespace(name=name, url=None, marker=marker, extras=extras,
                               specifier=SimpleNamespace(contains=lambda actual, **_: version in (None, actual)))

    def core(self):
        return [self.require(name) for name in sorted(hermes_acp_profile.CORE_EXCEPTIONS)]

    def test_profile_removes_only_the_three_reviewed_wheels(self):
        records = hermes_rebuild.read_sources()
        selected = hermes_acp_profile.select_sources(records, hermes_acp_profile.TEXT_PROFILE)
        original_ids = {row["id"] for row in records}
        self.assertEqual(original_ids - {row["id"] for row in selected},
                         {"wheel-browser-harness", "wheel-fetch-use", "wheel-firecrawl-anydoc"})
        self.assertEqual(hermes_acp_profile.select_sources(records, hermes_acp_profile.FULL_PROFILE), records)
        with self.assertRaisesRegex(hermes_acp_profile.ProfileError, "profile_sources_changed"):
            hermes_acp_profile.select_sources(selected, hermes_acp_profile.TEXT_PROFILE)

    def test_profile_rejects_even_optional_dependencies_on_an_excluded_wheel(self):
        closure = hermes_acp_profile.dependency_closure
        distributions = {"adapter": hermes_acp_profile.Distribution("1.0", frozenset(), ())}
        closure(distributions, self.core(), {"acp": [self.require("adapter", version="1.0")]})
        with self.assertRaisesRegex(hermes_acp_profile.ProfileError, "unsatisfied_profile_dependency"):
            closure(distributions, self.core(), {"acp": [self.require("adapter", version="2.0")]})
        distributions["adapter"] = hermes_acp_profile.Distribution(
            "1.0", frozenset(), (self.require("fetch-use", marker=SimpleNamespace(evaluate=lambda _: False)),),
        )
        with self.assertRaisesRegex(hermes_acp_profile.ProfileError, "excluded_transitive_dependency"):
            closure(distributions, self.core(), {})
        with self.assertRaisesRegex(hermes_acp_profile.ProfileError, "profile_roots_changed"):
            closure({}, [], {})

    def test_profile_checks_transitive_extras_when_they_are_requested(self):
        requested = {"acp": [self.require("adapter", extras={"secure"})]}
        extra_marker = SimpleNamespace(evaluate=lambda env: env["extra"] == "secure")
        adapter = hermes_acp_profile.Distribution(
            "1.0", frozenset({"secure"}), (self.require("transport", marker=extra_marker),),
        )
        with self.assertRaisesRegex(hermes_acp_profile.ProfileError, "unsatisfied_profile_dependency"):
            hermes_acp_profile.dependency_closure({"adapter": adapter}, self.core(), requested)
        hermes_acp_profile.dependency_closure({"adapter": adapter,
                                              "transport": hermes_acp_profile.Distribution("1.0", frozenset(), ())},
                                             self.core(), requested)


class SourceReconstructionTests(unittest.TestCase):
    def setUp(self):
        self.work_path = tempfile.TemporaryDirectory()
        self.addCleanup(self.work_path.cleanup)
        self.work = Path(self.work_path.name)

    def archive(self, entries):
        path = self.work / "source.tar.gz"
        with tarfile.open(path, "w:gz") as archive:
            for name, data, link in entries:
                item = tarfile.TarInfo(name)
                if link is not None:
                    item.type = tarfile.SYMTYPE
                    item.linkname = link
                    archive.addfile(item)
                else:
                    item.size = len(data)
                    item.mode = 0o755
                    archive.addfile(item, io.BytesIO(data))
        return path

    def test_resolves_only_internal_archive_links_to_regular_bytes(self):
        archive = self.archive([("public/bin/python", b"fixture", None),
                                ("public/python", b"", "bin/python")])
        output = self.work / "output"
        hermes_rebuild.unpack_archive(archive, output, "public", self.work)
        original = output / "bin/python"
        alias = output / "python"
        self.assertEqual(alias.read_bytes(), original.read_bytes())
        self.assertFalse(alias.is_symlink())
        self.assertEqual(alias.stat().st_mode & 0o777, 0o755)

    def test_refuses_traversal_duplicate_and_link_cycle(self):
        for entries in (
            [("public/tool", b"", "../../outside")],
            [("public/tool", b"", "/public/target")],
            [("public/tool", b"", "other"), ("public/other", b"", "tool")],
            [("public/tool", b"one", None), ("public/tool", b"two", None)],
            [("public/../tool", b"fixture", None)],
        ):
            with self.subTest(entries=entries):
                path = self.archive(entries)
                with self.assertRaises(hermes_rebuild.RebuildError):
                    hermes_rebuild.unpack_archive(path, self.work / "output", "public", self.work)

    def test_inventory_records_bounded_aggregate_signals(self):
        root = self.work / "bundle"
        (root / "hermes").mkdir(parents=True)
        fixture = root / "hermes/.env"
        fixture.write_text("-----BEGIN " + "PRIVATE KEY-----\nSYNTHETIC\n")
        files, size, signals, private = hermes_rebuild.inventory(root)
        self.assertEqual(files["hermes/.env"], hermes_rebuild.sha(fixture))
        self.assertEqual(size, fixture.stat().st_size)
        self.assertEqual(signals, {"private_key_header": 1, "sensitive_filename": 1})
        self.assertIn("hermes/.env", private)
        self.assertNotIn("SYNTHETIC", json.dumps(private))

    def test_recipes_use_locked_public_origins(self):
        records = hermes_rebuild.read_sources()
        self.assertEqual(len(records), 95)
        self.assertEqual(sum(row["id"].startswith("wheel-") for row in records), 91)
        bad = {"id": "fixture", "bytes": 3, "sha256": "0" * 64}
        path = self.work / "fixture"
        path.write_bytes(b"bad")
        with self.assertRaisesRegex(hermes_rebuild.RebuildError, "source_digest_fixture"):
            hermes_rebuild.obtain(bad, path, False)

    def test_installs_only_bound_and_verified_native_notices(self):
        contents = b"Copyright testing fixture"
        member = "fixture-1.0.0/LICENSE"
        archive = self.archive([(member, contents, None), ("fixture-1.0.0/lib.rs", b"unused", None)])
        cached = archive.rename(self.work / "fixture-1.0.0.crate")
        wheel = "a" * 64
        digest = hashlib.sha256(contents).hexdigest()
        sources = {"version": 1, "package": "firecrawl-anydoc", "wheel_sha256": wheel,
                   "registry_sources": [{
                       "name": "fixture", "version": "1.0.0", "archive_bytes": cached.stat().st_size,
                       "archive_sha256": hermes_rebuild.sha(cached),
                       "archive_url": "https://static.crates.io/crates/fixture/fixture-1.0.0.crate",
                       "public_notices": [{"member": member, "sha256": digest, "bytes": len(contents)}],
                   }]}
        root = self.work / "bundle"
        inputs = {"wheel-firecrawl-anydoc": wheel}
        installed = hermes_rebuild.install_native_notices(root, self.work, sources, inputs, False)
        [path] = installed
        self.assertEqual(installed[path], digest)
        self.assertEqual((root / path).read_bytes(), contents)
        self.assertFalse(list(root.rglob("lib.rs")))
        self.assertEqual(hermes_rebuild.signal_origins({path: {"sha256": digest}}, [], installed),
                         {"pinned_native_notice": 1})
        with self.assertRaisesRegex(hermes_rebuild.RebuildError, "native_notice_wheel_digest"):
            hermes_rebuild.install_native_notices(root, self.work, sources, {}, False)
        row, = sources["registry_sources"]
        row["public_notices"][0]["sha256"] = "b" * 64
        with self.assertRaisesRegex(hermes_rebuild.RebuildError, "notice_digest"):
            hermes_rebuild.install_native_notices(root, self.work, sources, inputs, False)

    def test_private_sbom_preserves_declared_requirements_and_marks_incomplete_composition(self):
        wheel = self.work / "fixture-1.0-py3-none-any.whl"
        requirement = 'other; python_version >= "3.14"'
        with zipfile.ZipFile(wheel, "w") as archive:
            archive.writestr("fixture-1.0.dist-info/METADATA", (
                "Metadata-Version: 2.4\nName: fixture\nVersion: 1.0\n"
                f"Requires-Dist: {requirement}\nLicense-Expression: MIT\n\n"
            ))
        record = {"id": "wheel-fixture", "sha256": hermes_rebuild.sha(wheel),
                  "url": "https://example.invalid/fixture.whl"}
        output = self.work / "private-sbom.cdx.json"
        self.assertEqual(hermes_sbom.write(output, "a" * 64, "b" * 64, [record],
                                          {"wheel-fixture": wheel}, {}), 1)
        self.assertEqual(json.loads(output.read_bytes())["compositions"][0]["aggregate"], "incomplete")
        [component] = json.loads(output.read_bytes())["components"]
        self.assertEqual(component["hashes"][0]["content"], record["sha256"])
        self.assertIn({"name": "reddington:wheel:Requires-Dist", "value": requirement},
                      component["properties"])
        with self.assertRaisesRegex(ValueError, "identity mismatch"):
            hermes_sbom.wheel_metadata(wheel, "wheel-other")

    @unittest.skipUnless(shutil.which("zstd"), "zstd CLI unavailable")
    def test_archive_omits_staging_paths_and_file_times(self):
        archives = []
        for name, stamp in (("one", 1), ("two", 2)):
            output = self.work / name
            root = output / "bundle"
            root.mkdir(parents=True)
            file = root / "fixture"
            file.write_bytes(b"sample")
            os.utime(file, (stamp, stamp))
            (output / "manifest.json").write_text("{}\n")
            archives.append(hermes_rebuild.sha(hermes_rebuild.pack(root, output)))
        self.assertEqual(*archives)


class IndependentApprovalTests(unittest.TestCase):
    head, manifest, archive = "a" * 40, "b" * 64, "c" * 64

    def setUp(self):
        self.run = {
            "id": 12, "run_attempt": 2, "head_sha": self.head, "head_branch": hermes_approval.REF,
            "repository": {"full_name": hermes_approval.REPOSITORY},
            "head_repository": {"full_name": hermes_approval.REPOSITORY},
            "event": "push", "path": hermes_approval.WORKFLOW,
            "actor": {"login": "synthetic-launcher"}, "triggering_actor": {"login": "synthetic-launcher"},
        }
        self.environment = {"name": hermes_approval.ENVIRONMENT, "id": 2, "protection_rules": [{
            "type": "required_reviewers", "prevent_self_review": True,
            "reviewers": [{"type": "User", "reviewer": {"login": hermes_approval.OWNER}}],
        }]}
        comment = hermes_approval.review_comment(self.head, 12, 2, self.manifest, self.archive)
        self.reviews = [{"comment": comment, "state": "approved", "user": {"login": hermes_approval.OWNER},
                         "environments": [{"name": hermes_approval.ENVIRONMENT, "id": 2}]}]

    def verify(self, run=None, environment=None, reviews=None):
        return hermes_approval.verify_review(
            self.run if run is None else run, self.environment if environment is None else environment,
            self.reviews if reviews is None else reviews, self.head, 12, 2, self.manifest, self.archive,
        )

    def test_needs_an_independent_review_bound_to_every_digest_and_attempt(self):
        self.verify()
        for rejection in (
            {**self.reviews[0], "comment": self.reviews[0]["comment"].replace("attempt=2", "attempt=1")},
            {**self.reviews[0], "comment": self.reviews[0]["comment"].replace(self.archive, "d" * 64)},
            {**self.reviews[0], "user": {"login": "synthetic-launcher"}},
            {**self.reviews[0], "state": "rejected"},
        ):
            with self.assertRaisesRegex(hermes_approval.NotApproved, "independent_review_missing"):
                self.verify(reviews=[rejection])
        with self.assertRaisesRegex(hermes_approval.NotApproved, "reviewer_not_independent"):
            self.verify(run={**self.run, "actor": {"login": hermes_approval.OWNER}})
        with self.assertRaisesRegex(hermes_approval.NotApproved, "workflow_binding"):
            self.verify(run={**self.run, "head_branch": "main"})
        unsafe = copy.deepcopy(self.environment)
        unsafe["protection_rules"][0]["prevent_self_review"] = False
        with self.assertRaisesRegex(hermes_approval.NotApproved, "review_protection"):
            self.verify(environment=unsafe)
        with self.assertRaisesRegex(hermes_approval.NotApproved, "review_protection"):
            self.verify(environment={**self.environment, "can_admins_bypass": True})

    def test_attribution_gates_stay_bound_to_the_included_distributions(self):
        hermes_approval.require_eligibility()
        with self.assertRaisesRegex(hermes_approval.NotApproved, "required_notices_pending"):
            hermes_approval.require_eligibility("full-v1")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lock = root / "hermes-rebuild-notices.lock.json"
            complete = {"missing_notices": [], "qualification_blockers": []}
            with patch.object(hermes_approval, "EVIDENCE", root):
                lock.write_text(json.dumps(complete))
                hermes_approval.require_eligibility()
                for key, reason in (("missing_notices", "required_notices_pending"),
                                    ("qualification_blockers", "attribution_review_pending")):
                    lock.write_text(json.dumps({**complete, key: [{"component": "pypng"}]}))
                    with self.assertRaisesRegex(hermes_approval.NotApproved, reason):
                        hermes_approval.require_eligibility()

    def test_operational_candidate_must_match_the_private_signal_review(self):
        lock = json.loads((hermes_approval.EVIDENCE / "hermes-signal-triage.json").read_bytes())
        evidence = {"status": "candidate_rebuilt_unapproved", "profile": "acp-text-v1",
                    "missing_notices": [], "native_notices_verified": 0,
                    "manifest_sha256": lock["manifest_sha256"], "signals_sha256": lock["signals_sha256"],
                    "signal_files": lock["reviewed_files"]}
        hermes_approval.review_triage(evidence)
        with self.assertRaisesRegex(hermes_approval.NotApproved, "signal_triage_digest"):
            hermes_approval.review_triage({**evidence, "signals_sha256": "a" * 64})
        with self.assertRaisesRegex(hermes_approval.NotApproved, "candidate_profile"):
            hermes_approval.review_triage({**evidence, "profile": "full-v1"})

    def test_current_lock_refuses_before_any_network_request(self):
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "empty.json"
            file.write_text("{}")
            completed = subprocess.run(
                [sys.executable, "-B", "-m", "rades.hermes_approval", "--evidence", str(file),
                 "--manifest", str(file), "--archive", str(file)],
                capture_output=True, text=True, check=False,
            )
        self.assertNotEqual(completed.returncode, 0)
        self.assertEqual(json.loads(completed.stdout)["code"], "candidate_profile")


if __name__ == "__main__":
    unittest.main()
