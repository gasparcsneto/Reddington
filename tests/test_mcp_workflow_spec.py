"""Reference model for the approval contract. It neither runs a workflow nor starts a peer."""

from dataclasses import asdict, dataclass, replace
import hashlib
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
REVIEW_MS = 600_000
APPROVAL_MS = 120_000
LEASE_MS = 10_000


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


@dataclass(frozen=True)
class Binding:
    workflow_id: str
    revision: int
    run_id: int
    node_id: str
    tool: str
    protocol: str
    schema_sha256: str
    arguments_sha256: str
    fixture_sha256: str

    def digest(self):
        return sha256(b"reddington:mcp-workflow-approval:v1\n" + compact(asdict(self)))


@dataclass(frozen=True)
class Login:
    operator: str
    issuer: str
    scope: str
    role: str = "operator"


@dataclass(frozen=True)
class Approval:
    login: Login
    approved_ms: int
    expires_ms: int


@dataclass(frozen=True)
class Lease:
    worker: str
    epoch: int
    reserved_ms: int
    deadline_ms: int


@dataclass(frozen=True)
class Gate:
    binding: Binding
    opened_ms: int
    state: str = "awaiting_approval"
    generation: int = 0
    approval: Approval | None = None
    lease: Lease | None = None
    consumed: bool = False
    child_ready: bool = False
    failure: str | None = None

    @property
    def wait_until(self):
        return self.opened_ms + REVIEW_MS

    def approve(self, reviewed, expected, login, live, bundle, now):
        if (
            self.state not in ("awaiting_approval", "ready")
            or not self.opened_ms <= now < self.wait_until
            or reviewed != self.binding.digest()
            or expected != self.generation
            or login.role != "operator" or login not in live
            or bundle != self.binding.fixture_sha256
        ):
            raise ValueError("approval denied")
        receipt = Approval(login, now, min(now + APPROVAL_MS, self.wait_until))
        return replace(self, state="ready", generation=expected + 1, approval=receipt)

    def reserve(self, generation, supervisor, live, bundle, now):
        receipt = self.approval
        if (
            self.state != "ready" or self.consumed or receipt is None
            or generation != self.generation
            or receipt.login.issuer != supervisor or receipt.login not in live
            or bundle != self.binding.fixture_sha256
            or not receipt.approved_ms <= now < receipt.expires_ms
        ):
            raise ValueError("reservation denied")
        lease = Lease(supervisor, 1, now, now + LEASE_MS)
        return replace(self, state="leased", lease=lease, consumed=True)

    def finish(self, lease, now):
        if self.state != "leased" or self.lease != lease or not lease.reserved_ms <= now < lease.deadline_ms:
            raise ValueError("stale lease")
        return replace(self, state="succeeded", child_ready=True)

    def cancel(self):
        if self.state not in ("awaiting_approval", "ready", "leased"):
            raise ValueError("run is already terminal")
        return replace(self, state="cancelled")

    def recover(self, now):
        if self.state == "leased" and now >= self.lease.deadline_ms:
            return replace(self, state="dead_letter", failure="mcp_outcome_unknown")
        if self.state in ("awaiting_approval", "ready") and now >= self.wait_until:
            return replace(self, state="dead_letter", approval=None, failure="mcp_approval_wait_expired")
        if self.state == "ready" and now >= self.approval.expires_ms:
            return replace(self, state="awaiting_approval", approval=None)
        return self


class WorkflowMcpSpecTests(unittest.TestCase):
    def setUp(self):
        self.document = json.loads((ROOT / "tests/fixtures/workflow-mcp-v2.json").read_text())
        node = self.document["nodes"][1]
        operation = node["mcp"]
        self.binding = Binding(
            self.document["id"], 5, 12, node["id"], operation["tool"], operation["protocol"],
            operation["schema_sha256"], sha256(compact(operation["arguments"])),
            operation["fixture_sha256"],
        )
        self.gate = Gate(self.binding, opened_ms=100)
        self.operator = Login("local-operator", "instance-a", "login-a")
        self.live = {self.operator}

    def approve(self, gate=None, *, now=100, login=None):
        gate = self.gate if gate is None else gate
        login = self.operator if login is None else login
        return gate.approve(gate.binding.digest(), gate.generation, login, {login},
                            gate.binding.fixture_sha256, now)

    def reserve(self, gate, *, now=101, supervisor=None, live=None, generation=None, bundle=None):
        return gate.reserve(
            gate.generation if generation is None else generation,
            self.operator.issuer if supervisor is None else supervisor,
            self.live if live is None else live,
            self.binding.fixture_sha256 if bundle is None else bundle, now,
        )

    def test_fixture_and_proposal_bind_every_reviewed_field(self):
        from integrations.mcp import schema_sha256
        from integrations.mcp_pure_contract import DESCRIPTOR, TOOL

        self.assertEqual((self.document["schema_version"], self.binding.tool), (2, TOOL))
        self.assertEqual(self.binding.schema_sha256, schema_sha256(DESCRIPTOR))
        sources = sorted((
            "integrations/__init__.py", "integrations/mcp.py", "integrations/mcp_pure.py",
            "integrations/mcp_pure_contract.py", "integrations/mcp_pure_peer.py", "integrations/stdio.py",
        ))
        manifest = "".join(f"{path}\t{sha256((ROOT / path).read_bytes())}\n" for path in sources)
        self.assertEqual(self.binding.fixture_sha256, sha256(("reddington:mcp-fixture:v1\n" + manifest).encode()))
        for field, value in asdict(self.binding).items():
            changed = replace(self.binding, **{field: value + 1 if isinstance(value, int) else value + "x"})
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "approval denied"):
                self.gate.approve(changed.digest(), 0, self.operator, self.live,
                                  self.binding.fixture_sha256, 100)
        unavailable = replace(self.operator, role="profile")
        with self.assertRaisesRegex(ValueError, "approval denied"):
            self.approve(login=unavailable)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(self.gate)

    def test_approval_generation_rejects_concurrent_or_superseded_grants(self):
        ready = self.approve()
        other = Login("another-operator", "instance-b", "login-b")
        with self.assertRaisesRegex(ValueError, "approval denied"):
            ready.approve(self.binding.digest(), 0, other, {other}, self.binding.fixture_sha256, 101)
        replaced = self.approve(ready, now=101, login=other)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(replaced, supervisor=other.issuer, live={other}, generation=1)
        leased = self.reserve(replaced, supervisor=other.issuer, live={other})
        self.assertTrue(leased.consumed)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(leased, supervisor=other.issuer, live={other})
        with self.assertRaisesRegex(ValueError, "approval denied"):
            self.approve(leased)

    def test_detached_worker_revoked_login_and_changed_bundle_cannot_reserve(self):
        ready = self.approve()
        for change in ({"supervisor": "common-worker"}, {"live": set()}, {"bundle": "new-bundle"}):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "reservation denied"):
                self.reserve(ready, **change)
        restarted = replace(self.operator, issuer="restored-instance", scope="fresh-login")
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(ready, supervisor=restarted.issuer, live={restarted})
        new = self.approve(ready, login=restarted)
        self.assertEqual(self.reserve(new, supervisor=restarted.issuer, live={restarted}).state, "leased")

    def test_expiry_boundaries_and_fresh_approval(self):
        ready = self.approve(now=150)
        expiry = ready.approval.expires_ms
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(ready, now=149)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(ready, now=expiry)
        pending = ready.recover(expiry)
        self.assertEqual(pending.state, "awaiting_approval")
        self.assertFalse(pending.consumed)
        self.assertEqual(self.approve(pending, now=expiry).generation, 2)
        last = self.approve(pending, now=pending.wait_until - 1)
        self.assertEqual(last.approval.expires_ms, pending.wait_until)
        with self.assertRaisesRegex(ValueError, "approval denied"):
            self.approve(last, now=last.wait_until)
        terminal = last.recover(last.wait_until)
        self.assertEqual((terminal.state, terminal.failure), ("dead_letter", "mcp_approval_wait_expired"))

    def test_cancel_orders_with_reservation_and_fences_late_result(self):
        ready = self.approve()
        before = ready.cancel()
        self.assertFalse(before.consumed)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(before)
        leased = self.reserve(ready)
        after = leased.cancel()
        self.assertTrue(after.consumed)
        self.assertFalse(after.child_ready)
        with self.assertRaisesRegex(ValueError, "stale lease"):
            after.finish(leased.lease, 102)

    def test_crash_after_reservation_has_no_automatic_retry(self):
        # Before spawn, in the peer and after reply share this durable state.
        leased = self.reserve(self.approve())
        failed = leased.recover(leased.lease.deadline_ms)
        self.assertEqual((failed.state, failed.failure), ("dead_letter", "mcp_outcome_unknown"))
        self.assertTrue(failed.consumed)
        self.assertFalse(failed.child_ready)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(failed)
        with self.assertRaisesRegex(ValueError, "stale lease"):
            failed.finish(leased.lease, leased.lease.deadline_ms)

    def test_current_checkpoint_releases_child_and_replay_has_new_review(self):
        leased = self.reserve(self.approve())
        with self.assertRaisesRegex(ValueError, "stale lease"):
            leased.finish(replace(leased.lease, epoch=leased.lease.epoch - 1), 102)
        succeeded = leased.finish(leased.lease, 102)
        self.assertTrue(succeeded.child_ready)
        replay = Gate(replace(self.binding, run_id=13), opened_ms=500)
        self.assertFalse(replay.consumed)
        with self.assertRaisesRegex(ValueError, "approval denied"):
            replay.approve(self.binding.digest(), 0, self.operator, self.live,
                           self.binding.fixture_sha256, 500)
        with self.assertRaisesRegex(ValueError, "reservation denied"):
            self.reserve(replay, now=501)
