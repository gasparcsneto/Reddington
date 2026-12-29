"""Phase 186: the last message of a chat thread, taken back or asked again."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(text, start):
    begin = text.index(start)
    return re.sub(r"\s+", "", text[begin:text.index("\n}\n", begin)])


class Phase186ContractTests(unittest.TestCase):
    def test_a_turn_is_noted_before_its_message_and_until_its_answer(self):
        api = read("src/studio_chat_api.rs")
        admitted = body_of(api, "async fn admit_user_message(")
        self.assertTrue(admitted.index("letturn=chat_turns::begin(&id);") < admitted.index("store.insert_chat_message(&id,insert)?"))
        plain = body_of(api, "async fn post_message(")
        self.assertTrue(plain.index("store.insert_chat_reply(") < plain.index("drop(turn);"))
        streamed = body_of(api, "fn start_admitted(")
        self.assertTrue(streamed.index("store.insert_chat_reply(") < streamed.index("drop(answering);"))

    def test_it_is_looked_at_and_taken_back_under_one_lock(self):
        undo = body_of(read("src/studio_chat_api.rs"), "async fn undo_message(")
        self.assertEqual(undo.count("db("), 1)
        self.assertTrue(undo.index("operator(&access,&identity)?;") < undo.index("chat_turns::answering(&id)")
                        < undo.index("store.undo_chat_message(&id,&request.message_id,request.through.as_deref())?"))

    def test_the_page(self):
        page = read("web/cloudroom-chat.js")
        self.assertIn("state.activeId = forked.id", page)
        self.assertNotIn("forked.session", page)
        self.assertIn("if (canUndo && item.role === 'user') takeBackButtons(item, item === last, article)", page)

    def test_what_is_sent_again_is_bound_to_its_thread(self):
        page = read("web/cloudroom-chat.js")
        asked = page[page.index("async function askAgain("):page.index("function takeBackButtons(")]
        self.assertTrue(asked.index("window.confirm(") < asked.index("await takeBack(place, item)")
                        < asked.index("!kept.isOpen(place)") < asked.index("await send("))
        self.assertEqual(asked.count("send("), 1)
        sent = page[page.index("async function send("):page.index("async function forkFrom(")]
        self.assertNotIn("${state.activeId}", sent)
        self.assertIn('include_str!("../web/chat-kept.js")', read("src/main.rs"))
        self.assertIn("node --input-type=module --check < web/chat-kept.js\n", read(".github/workflows/phase-0.yml"))

    def test_it_is_written_down_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase186_undo_last_smoke.py", steps)
        self.assertIn("python3 tests/studio_phase186_undo_last_smoke.py --browser", steps)
        self.assertIn("(Phase 186)", read("CHANGELOG.md"))
        self.assertIn("## Phase 186: the last message of a thread", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of taking back a chat message (Phase 186)", read("docs/RELEASE_READINESS.md"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Interruption and turn controls"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 186", row)


if __name__ == "__main__":
    unittest.main()
