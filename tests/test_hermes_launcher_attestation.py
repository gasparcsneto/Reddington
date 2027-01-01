"""An omitted ruleset bypass list never authorizes the launch."""

from copy import deepcopy
from datetime import datetime, timedelta, timezone
import unittest

from rades import hermes_ruleset_attestation as attest


class AttestationTests(unittest.TestCase):
    def setUp(self):
        self.now = datetime(2027, 1, 1, 22, tzinfo=timezone.utc)
        self.run_created = self.now - timedelta(seconds=90)
        posted = (self.now - timedelta(seconds=20)).isoformat()
        self.binding = {"repository": "gasparcsneto/Reddington", "launcher_sha": "a" * 40,
                        "launcher_ref": "refs/heads/ops/rades-hermes-launcher", "run_id": 42, "run_attempt": 2}
        self.policy = {"ruleset": {"id": 31059138, "revision": "one", "refs": ["test"]},
                       "environments": [{"id": 1, "updated_at": "old"}, {"id": 2, "updated_at": "new"}]}
        self.bypass = [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}]
        self.comment = {"id": 19, "author_association": "OWNER", "created_at": posted, "updated_at": posted,
                        "body": attest.render(self.binding, self.policy, self.bypass),
                        "user": {"id": attest.OWNER_ID, "login": attest.OWNER, "type": "User"}}

    def match(self, comments, binding=None):
        return attest.matching_attestation(comments, self.binding if binding is None else binding,
                                           self.now, self.run_created)

    def test_policy_revision_compares_the_same_instant_across_timezones(self):
        hosted = attest.timestamp("2027-01-01T22:00:11.160Z")
        admin = attest.timestamp("2027-01-01T19:00:11.160-03:00")
        self.assertEqual(hosted.isoformat(), admin.isoformat())
        self.assertNotEqual(hosted, attest.timestamp("2027-01-01T22:00:11.161Z"))
        with self.assertRaisesRegex(ValueError, "timestamp_without_offset"):
            attest.timestamp("2027-01-01T22:00:11")

    def test_authenticated_complete_record_matches_live_policy(self):
        record, identifier = self.match([self.comment])
        self.assertEqual(identifier, 19)
        attest.verify_policies(record, self.policy, None, self.bypass)
        attest.verify_policies(record, self.policy, self.bypass, self.bypass)

    def test_no_record_or_wrong_owner_never_matches(self):
        self.assertIsNone(self.match([]))
        for changes in ({"author_association": "COLLABORATOR"}, {"user": {**self.comment["user"], "id": 4}},
                        {"user": {**self.comment["user"], "type": "Bot"}}):
            self.assertIsNone(self.match([{**self.comment, **changes}]))

    def test_wrong_run_attempt_sha_and_ref_do_not_replay(self):
        for field, value in (("run_id", 43), ("run_attempt", 3), ("launcher_ref", "refs/heads/main"),
                             ("launcher_sha", "b" * 40), ("repository", "other/Reddington")):
            with self.subTest(field=field):
                self.assertIsNone(self.match([self.comment], {**self.binding, field: value}))

    def test_stale_edited_future_and_duplicate_records_fail_closed(self):
        stale = (self.now - attest.MAX_AGE - timedelta(seconds=1)).isoformat()
        self.assertIsNone(self.match([{**self.comment, "created_at": stale, "updated_at": stale}]))
        for changes in ({"updated_at": self.now.isoformat()}, {"created_at": self.run_created.isoformat(),
                                                              "updated_at": self.now.isoformat()},
                        {"created_at": (self.now + timedelta(minutes=1)).isoformat(),
                         "updated_at": (self.now + timedelta(minutes=1)).isoformat()},
                        {"body": attest.MARKER + '{"binding":{},"binding":{}}'}):
            with self.assertRaisesRegex(attest.InvalidAttestation, "administrative_attestation_invalid"):
                self.match([{**self.comment, **changes}])
        with self.assertRaisesRegex(attest.InvalidAttestation, "administrative_attestation_ambiguous"):
            self.match([self.comment, {**self.comment, "id": 20}])

    def test_full_bypass_and_both_revisions_are_required(self):
        record, _ = self.match([self.comment])
        for field in ("ruleset", "environments"):
            changed = deepcopy(self.policy)
            if field == "ruleset":
                changed[field]["revision"] = "drifted"
            else:
                changed[field][0]["updated_at"] = "drifted"
            with self.assertRaisesRegex(attest.InvalidAttestation, "administrative_attestation_policy_mismatch"):
                attest.verify_policies(record, changed, None, self.bypass)
        with self.assertRaisesRegex(attest.InvalidAttestation, "administrative_attestation_policy_mismatch"):
            attest.verify_policies({**record, "bypass_actors": []}, self.policy, None, self.bypass)
        with self.assertRaisesRegex(attest.InvalidAttestation, "administrative_attestation_bypass_mismatch"):
            attest.verify_policies(record, self.policy, [{"actor_type": "Integration"}], self.bypass)


if __name__ == "__main__":
    unittest.main()
