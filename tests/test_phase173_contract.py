"""Phase 173: what the Studio's own streams do when their reader does not read, as the source says it."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return re.sub(r"\s+", "", text)


class Phase173Contract(unittest.TestCase):
    def test_the_canvas_stream_writes_through_the_outlet_only(self):
        streams = read("src/token_streams.rs")
        watch = streams[streams.index("async fn watch_run_tokens("):streams.index("const QUEUED_TOKEN_EVENTS: usize = 64;")]
        self.assertIn("let (outlet, receiver) = Outlet::for_reader(QUEUED_TOKEN_EVENTS);", watch)
        self.assertIn("tokio::spawn(follow_run_tokens(store, id, backlog, tokens, outlet));", watch)
        self.assertNotIn("mpsc::channel", watch)
        follow = streams[streams.index("async fn follow_run_tokens("):streams.index("/// Hands a stream its last event,")]
        self.assertNotIn("sender", follow)
        self.assertEqual(follow.count("outlet.send("), 4)
        self.assertEqual(squash(follow).count("outlet.send(event(\"end\","), 1)
        self.assertIn("_ = outlet.closed() => break,", follow)
        # However the stream ends, the reader's place among the run's readers is given back.
        tail = squash(follow[follow.rindex("break;"):])
        self.assertTrue(tail.endswith("drop(tokens);release_run(id);}"), tail[-80:])
        self.assertNotIn("return", follow)
        # Text relayed from another process is still waited for before the end.
        self.assertLess(follow.index("settle_relay(store.clone(), id).await"), follow.index('event("end"'))

    def test_the_outlet_is_one_type_for_every_stream(self):
        api = read("src/published_apps_api.rs")
        self.assertIn("pub(crate) struct Outlet<T = Frame> {", api)
        shared = api[api.index("impl<T> Outlet<T> {"):api.index("pub(crate) async fn follow_answer(")]
        self.assertIn("pub(crate) async fn send(&mut self, frame: T) -> bool {", shared)
        self.assertIn("sender.send_timeout(frame, self.patience).await", shared)
        self.assertIn("self.patience = self.patience.saturating_sub(begun.elapsed());", shared)
        self.assertIn("ops_guard::count(Counter::StreamsStalled, 1);", shared)
        self.assertIn("Duration::from_millis(ops_guard::limits().stream_reader_wait_ms),", shared)

    def test_the_last_event_of_chat_and_arena_has_the_same_wait(self):
        streams = read("src/token_streams.rs")
        last = streams[streams.index("pub(crate) async fn send_last<T>("):streams.index("#[cfg(test)]\nmod tests {")]
        self.assertIn("Duration::from_millis(ops_guard::limits().stream_reader_wait_ms)", last)
        self.assertIn("sender.send_timeout(last, patience).await", last)
        self.assertIn("Err(mpsc::error::SendTimeoutError::Timeout(_)) => {\n            ops_guard::count(Counter::StreamsStalled, 1);", last)
        for path in ("src/studio_chat_api.rs", "src/studio_arena_api.rs"):
            text = read(path)
            self.assertEqual(text.count("token_streams::send_last(&sender, last).await;"), 1, path)
            # Nothing else of these streams waits for the reader.
            self.assertNotIn("sender.send(", text, path)
        chat = read("src/studio_chat_api.rs")
        self.assertLess(chat.index("store.finish_harness_turn_with_reply"), chat.index("token_streams::send_last(&sender, last)"))

    def test_the_tests_hold_the_body_and_have_their_own_deadline(self):
        streams = read("src/token_streams.rs")
        tests = streams[streams.index("mod reader_wait_tests {"):]
        for name in ("a_reader_who_does_not_read_is_given_up_on_and_holds_the_run_no_longer",
                     "a_reader_who_reads_gets_every_word_and_the_end",
                     "a_reader_who_leaves_a_silent_run_is_let_go_at_once",
                     "a_reader_who_stops_reading_at_the_end_gets_no_end_after_a_hole",
                     "the_last_event_of_a_stream_waits_for_its_reader_only_so_long"):
            self.assertIn(f"async fn {name}()", tests)
        # A test of a wait that may never end has a deadline of its own.
        self.assertGreaterEqual(tests.count("tokio::time::timeout("), 4)

    def test_ci_and_docs(self):
        self.assertIn("python3 tests/studio_phase173_stream_reader_wait_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 173)", read("CHANGELOG.md"))
        self.assertIn("## Phase 173: the Studio's own streams wait for their reader only so long", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the reader wait on the Studio's own streams (Phase 173)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("since Phase 173 a run's live text on the canvas", read("docs/OPERATIONAL_PROTECTION.md"))
        self.assertIn("a run's live text, the end of a chat or", read(".env.example"))


if __name__ == "__main__":
    unittest.main()
