"""Serial reference for ACP broker invariants. No process or networking claims."""

from dataclasses import dataclass
import unittest


@dataclass(frozen=True)
class ProviderReceipt:
    attempt: int
    input_tokens: int
    output_tokens: int
    finished: bool = True


class Reservation:
    def __init__(self, attempt, policy_generation, deadline):
        self.attempt = attempt
        self.policy_generation = policy_generation
        self.deadline = deadline
        self.result = "running"
        self.slot = "reserved"
        self.rendered_tokens = None
        self.usage = None

    def live(self, generation, now):
        return self.result == "running" and generation == self.policy_generation and now < self.deadline

    def open_generation(self, generation, now, *, rendered_tokens, has_tools=False):
        if (not self.live(generation, now) or self.rendered_tokens is not None
                or has_tools or type(rendered_tokens) is not int
                or not 0 <= rendered_tokens <= 4096 - 96):
            return False
        self.rendered_tokens = rendered_tokens
        return True

    def stop(self, result):
        if self.result == "running":
            self.result = result
            self.slot = "cleaning"

    def finish(self, generation, now, provider_receipt=None):
        if not self.live(generation, now) or self.rendered_tokens is None:
            return False
        if provider_receipt is not None:
            receipt = provider_receipt
            if not receipt.finished or receipt.attempt != self.attempt:
                return False
            if (type(receipt.input_tokens) is not int or receipt.input_tokens != self.rendered_tokens
                    or type(receipt.output_tokens) is not int or not 0 <= receipt.output_tokens <= 96):
                self.stop("failed")
                return False
            self.usage = (receipt.input_tokens, receipt.output_tokens)
        self.stop("succeeded")
        return True

    def release(self, *, empty_cgroup, closed_connections, removed_private_data):
        if self.slot == "cleaning" and empty_cgroup and closed_connections and removed_private_data:
            self.slot = "free"
            return True
        return False


class HermesAcpBoundaryContract(unittest.TestCase):
    def setUp(self):
        self.turn = Reservation(attempt=7, policy_generation=3, deadline=45)

    def test_refuses_revoked_generation_and_tools_before_opening_peer(self):
        self.assertFalse(self.turn.open_generation(2, 1, rendered_tokens=300))
        self.assertFalse(self.turn.open_generation(3, 1, rendered_tokens=300, has_tools=True))
        self.assertIsNone(self.turn.rendered_tokens)
        self.assertTrue(self.turn.open_generation(3, 1, rendered_tokens=300))

    def test_template_budget_boundary_and_single_generation(self):
        for value in (None, True, -1, 4001):
            with self.subTest(value=value):
                self.assertFalse(self.turn.open_generation(3, 1, rendered_tokens=value))
        self.assertTrue(self.turn.open_generation(3, 1, rendered_tokens=4000))
        self.assertFalse(self.turn.open_generation(3, 2, rendered_tokens=2000))
        self.assertEqual(self.turn.rendered_tokens, 4000)

    def test_cancel_fences_late_turn_and_requires_confirmed_cleanup(self):
        self.assertTrue(self.turn.open_generation(3, 1, rendered_tokens=552))
        self.turn.stop("cancelled")
        self.turn.stop("failed")
        self.assertFalse(self.turn.finish(3, 2, ProviderReceipt(7, 552, 8)))
        self.assertIsNone(self.turn.usage)
        self.assertEqual(self.turn.result, "cancelled")
        for missing in ("empty_cgroup", "closed_connections", "removed_private_data"):
            with self.subTest(missing=missing):
                evidence = dict.fromkeys(
                    ("empty_cgroup", "closed_connections", "removed_private_data"), True
                )
                evidence[missing] = False
                self.assertFalse(self.turn.release(**evidence))
                self.assertEqual(self.turn.slot, "cleaning")
        self.assertTrue(self.turn.release(
            empty_cgroup=True, closed_connections=True, removed_private_data=True
        ))
        self.assertEqual(self.turn.slot, "free")

    def test_expiration_or_changed_policy_fences_completion(self):
        self.assertTrue(self.turn.open_generation(3, 0, rendered_tokens=552))
        self.assertFalse(self.turn.finish(4, 1, ProviderReceipt(7, 552, 8)))
        self.assertFalse(self.turn.finish(3, 45, ProviderReceipt(7, 552, 8)))
        self.turn.stop("interrupted")
        self.assertIsNone(self.turn.usage)
        self.assertEqual(self.turn.slot, "cleaning")

    def test_missing_usage_and_wrong_attempt_never_supply_counters(self):
        self.assertTrue(self.turn.open_generation(3, 1, rendered_tokens=552))
        self.assertFalse(self.turn.finish(3, 2, ProviderReceipt(6, 552, 8)))
        self.assertFalse(self.turn.finish(3, 2, ProviderReceipt(7, 552, 8, finished=False)))
        self.assertTrue(self.turn.finish(3, 3))
        self.assertIsNone(self.turn.usage)

    def test_validated_usage_occurs_once_and_limit_mismatch_fails(self):
        self.assertTrue(self.turn.open_generation(3, 1, rendered_tokens=552))
        self.assertTrue(self.turn.finish(3, 2, ProviderReceipt(7, 552, 8)))
        self.assertFalse(self.turn.finish(3, 3, ProviderReceipt(7, 552, 9)))
        self.assertEqual(self.turn.usage, (552, 8))

        for receipt in (ProviderReceipt(8, 551, 8), ProviderReceipt(8, 552, 97)):
            with self.subTest(receipt=receipt):
                turn = Reservation(attempt=8, policy_generation=3, deadline=45)
                self.assertTrue(turn.open_generation(3, 1, rendered_tokens=552))
                self.assertFalse(turn.finish(3, 2, receipt))
                self.assertIsNone(turn.usage)
                self.assertEqual((turn.result, turn.slot), ("failed", "cleaning"))
