"""Serial reference model for proposed profile inference admission and fencing."""

from dataclasses import dataclass, replace
import unittest


@dataclass(frozen=True)
class Login:
    role: str = "profile"
    profile: str = "alpha"
    session_id: int = 1
    active: bool = True


@dataclass(frozen=True)
class Request:
    profile: str = "alpha"
    session: str = "discussion"
    key: str = "turn-1"
    prompt: str = "Summarize these notes"
    skill: tuple[str, int, str, int] | None = None
    memory_key: str | None = None


@dataclass
class Turn:
    request: Request
    started_by: Login
    attempt: int
    deadline: int
    memory_snapshot: tuple[str, int] | None
    state: str = "running"
    result: str | None = None


class Decisions:
    """Each call models one ordered decision, without transport or persistence."""

    def __init__(self):
        self.turns = {}
        self.grants = {}
        self.memory = {}
        self.allowed = {"alpha"}

    @staticmethod
    def scope(login, profile):
        if not login or not login.active:
            return 401
        if login.role != "profile" or login.profile != profile:
            return 403
        return 200

    @staticmethod
    def key(request):
        return request.profile, request.session, request.key

    def admit(self, login, request, now, *, available=True):
        scope = self.scope(login, request.profile)
        if scope != 200:
            return scope, None
        if request.profile not in self.allowed:
            return 403, None
        if request.skill and self.grants.get((request.profile, request.skill[0])) != request.skill:
            return 403, None
        key = self.key(request)
        if key in self.turns:
            existing = self.turns[key]
            return (200, existing) if existing.request == request else (409, None)
        if not available:
            return 429, None
        snapshot = None
        if request.memory_key:
            snapshot = self.memory.get((request.profile, request.memory_key))
            if snapshot is None:
                return 404, None
        turn = Turn(request, login, len(self.turns) + 1, now + 45, snapshot)
        self.turns[key] = turn
        return 202, turn

    def consult(self, login, request):
        scope = self.scope(login, request.profile)
        if scope != 200:
            return scope, None
        turn = self.turns.get(self.key(request))
        return (200, turn) if turn else (404, None)

    def finish(self, login, request, attempt, now, result):
        turn = self.turns[self.key(request)]
        if (turn.state != "running" or turn.attempt != attempt or now >= turn.deadline
                or login != turn.started_by or self.scope(login, request.profile) != 200):
            return False
        turn.state = "succeeded"
        turn.result = result
        return True

    def cancel(self, request, attempt):
        turn = self.turns[self.key(request)]
        if turn.state == "running" and turn.attempt == attempt:
            turn.state = "cancelled"

    def recover(self, now):
        for turn in self.turns.values():
            if turn.state == "running" and now >= turn.deadline:
                turn.state = "interrupted"


class ProfileInferenceContract(unittest.TestCase):
    def setUp(self):
        self.store = Decisions()
        self.alpha = Login()
        self.request = Request()

    def test_admission_requires_live_profile_and_explicit_model_grant(self):
        cases = [(None, 401), (replace(self.alpha, active=False), 401),
                 (Login(role="operator"), 403), (Login(profile="beta"), 403)]
        for login, status in cases:
            self.assertEqual(self.store.admit(login, self.request, 0), (status, None))
        self.store.allowed.clear()
        self.assertEqual(self.store.admit(self.alpha, self.request, 0), (403, None))
        self.assertEqual(self.store.turns, {})

    def test_skill_generation_fences_readmission_and_memory_is_snapshotted(self):
        selection = ("notes", 1, "digest", 1)
        request = replace(self.request, skill=selection, memory_key="plan")
        self.store.grants["alpha", "notes"] = selection
        self.store.memory["beta", "plan"] = ("other profile", 0)
        self.assertEqual(self.store.admit(self.alpha, request, 0), (404, None))
        self.store.memory["alpha", "plan"] = ("first note", 1)
        status, turn = self.store.admit(self.alpha, request, 0)
        self.assertEqual(status, 202)
        self.store.memory["alpha", "plan"] = ("new note", 2)
        self.store.grants["alpha", "notes"] = ("notes", 1, "digest", 3)
        self.assertEqual(self.store.admit(self.alpha, request, 1), (403, None))
        self.assertEqual(turn.memory_snapshot, ("first note", 1))
        self.assertIs(self.store.consult(self.alpha, request)[1], turn)

    def test_no_extra_turn_for_same_key_or_unavailable_slot(self):
        self.assertEqual(self.store.admit(self.alpha, self.request, 0, available=False), (429, None))
        self.assertEqual(self.store.turns, {})
        status, first = self.store.admit(self.alpha, self.request, 0)
        self.assertEqual(status, 202)
        self.assertEqual(self.store.admit(self.alpha, self.request, 1, available=False), (200, first))
        different = replace(self.request, prompt="different")
        self.assertEqual(self.store.admit(self.alpha, different, 1), (409, None))
        self.assertEqual(len(self.store.turns), 1)

    def test_logout_replacement_cancel_and_deadline_fence_late_completion(self):
        _, cancelled = self.store.admit(self.alpha, self.request, 0)
        logout = replace(self.alpha, active=False)
        new_login = replace(self.alpha, session_id=2)
        self.assertFalse(self.store.finish(logout, self.request, cancelled.attempt, 5, "late"))
        self.assertFalse(self.store.finish(new_login, self.request, cancelled.attempt, 5, "late"))
        self.store.cancel(self.request, cancelled.attempt)
        self.assertFalse(self.store.finish(self.alpha, self.request, cancelled.attempt, 6, "late"))
        self.assertEqual(cancelled.state, "cancelled")
        another = replace(self.request, key="turn-2")
        _, interrupted = self.store.admit(self.alpha, another, 10)
        self.store.recover(now=54)
        self.assertEqual(interrupted.state, "running")
        self.assertFalse(self.store.finish(self.alpha, another, interrupted.attempt, 55, "late"))
        self.store.recover(now=55)
        status, known = self.store.admit(new_login, another, 56)
        self.assertEqual((status, known.state, known.result), (200, "interrupted", None))

    def test_confirmed_result_can_be_read_by_new_login_in_same_profile(self):
        _, turn = self.store.admit(self.alpha, self.request, 0)
        self.assertFalse(self.store.finish(self.alpha, self.request, turn.attempt + 1, 4, "wrong attempt"))
        self.assertTrue(self.store.finish(self.alpha, self.request, turn.attempt, 5, "confirmed"))
        self.assertFalse(self.store.finish(self.alpha, self.request, turn.attempt, 6, "overwrite"))
        self.store.allowed.clear()
        new_login = replace(self.alpha, session_id=2)
        self.assertEqual(self.store.consult(new_login, self.request)[1].result, "confirmed")
        self.assertEqual(self.store.consult(Login(profile="beta"), self.request), (403, None))


if __name__ == "__main__":
    unittest.main()
