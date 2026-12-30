"""Phase 176: several runs replayed by one call, as the source says it."""
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return re.sub(r"\s+", "", text)


class Phase176Contract(unittest.TestCase):
    def test_the_call_is_checked_whole_before_any_run_is_replayed(self):
        api = read("src/runs_replay_api.rs")
        handler = api[api.index("async fn replay_many("):api.index("#[cfg(test)]")]
        self.assertIn("const MAX_RUNS: usize = 50;", api)
        self.assertIn("const MAX_BODY: usize = 16 * 1024;", api)
        self.assertIn("post(replay_many).layer(DefaultBodyLimit::max(MAX_BODY)),", api)
        self.assertIn("#[serde(deny_unknown_fields)]\nstruct ReplayMany {\n    run_ids: Vec<i64>,\n}", api)
        first_replay = min(handler.index("store.replay_mcp("), handler.index("store.replay(run, now_ms())"))
        for refusal in (
            "runs.is_empty() || runs.len() > MAX_RUNS",
            "runs.iter().any(|run| *run < 1)",
            "runs.iter().collect::<BTreeSet<_>>().len() != runs.len()",
        ):
            self.assertIn(refusal, handler)
            self.assertLess(handler.index(refusal), first_replay)

    def test_each_run_takes_the_way_of_its_own_replay(self):
        api = read("src/runs_replay_api.rs")
        main = read("src/main.rs")
        handler = squash(api[api.index("async fn replay_many("):api.index("#[cfg(test)]")])
        one = squash(main[main.index("async fn replay("):main.index("async fn cancel(")])
        # Supervised when MCP supervision is on, plain otherwise: the two ways of one run's replay.
        self.assertIn("ifsupervisor.is_some(){mcp_workflow::authorized(store,supervisor,identity,access,", handler)
        self.assertIn("ifsupervisor.is_some(){mcp_workflow::authorized(store,supervisor,identity,access,", one)
        self.assertIn("store.replay_mcp(run,authority.fixture,now_ms())", handler)
        self.assertIn("s.replay_mcp(id,authority.fixture,now_ms())", one)
        self.assertIn("store.replay(run,now_ms())", handler)
        self.assertIn("s.replay(id,now_ms())", one)
        # A refusal is named as the API names any error.
        self.assertIn("let (_, error, message) = ApiError(error).described();", api)
        self.assertIn("let (status, code, message) = self.described();", main)
        self.assertIn(".merge(runs_replay_api::routes())", main)

    def test_the_route_is_an_editors_and_is_described(self):
        self.assertIn('("/api/runs", Viewer, Editor),', read("src/access_roles.rs"))
        document = json.loads(read("src/openapi.json"))
        operation = document["paths"]["/api/runs/replay"]["post"]
        self.assertEqual(operation["operationId"], "replayRuns")
        self.assertEqual(operation["security"], [{"studio": []}])
        self.assertEqual(set(operation["responses"]), {"200", "400", "401", "403"})
        body = operation["requestBody"]["content"]["application/json"]["schema"]
        self.assertEqual(body["properties"]["run_ids"]["maxItems"], 50)
        answer = operation["responses"]["200"]["content"]["application/json"]["schema"]
        self.assertEqual(answer["required"], ["replayed", "refused"])
        self.assertEqual(answer["properties"]["replayed"]["items"]["required"], ["run_id", "new_run_id", "revision"])
        self.assertEqual(answer["properties"]["refused"]["items"]["required"], ["run_id", "error", "message"])

    def test_the_page_replays_the_failed_runs_it_shows_after_asking(self):
        page = read("web/index.html")
        script = read("web/trigger-runtime.js")
        # Beside Compare Runs, inside the drawer: nothing new in the header.
        self.assertIn('<button id="compare-runs" type="button" disabled>Compare Runs</button>\n      <button id="replay-failed-runs" type="button" disabled>Replay failed runs shown</button>', page)
        self.assertEqual(page.count("replay-failed-runs"), 1)
        self.assertIn("const REPLAY_AT_ONCE = 50", script)
        self.assertIn("state.history.filter(item => item.state === 'dead_letter').map(item => item.run_id).sort((a, b) => a - b)", script)
        offer = script[script.index("async function replayFailed()"):]
        offer = offer[:offer.index("\n  }\n") + 1]
        self.assertIn("const runs = failedShown().slice(0, REPLAY_AT_ONCE)", offer)
        self.assertIn("if (!runs.length) return", offer)
        self.assertLess(offer.index("if (!window.confirm(asked)) return"), offer.index("request('/api/runs/replay', { run_ids: runs })"))
        self.assertIn("its steps can have side effects again", offer)
        self.assertIn("await refresh()", offer)
        self.assertIn("again.disabled = failed === 0", script)
        self.assertIn("byId('replay-failed-runs')?.addEventListener('click', () => runUi(() => replayFailed()))", script)

    def test_the_page_sends_one_call_at_a_time_and_never_again_by_itself(self):
        script = read("web/trigger-runtime.js")
        offer = script[script.index("async function replayFailed()"):script.index("async function open()")]
        # Nothing is asked or sent while a call is on its way.
        self.assertTrue(offer.startswith("async function replayFailed() {\n    if (replaying) return\n"), offer[:90])
        self.assertLess(offer.index("if (!window.confirm(asked)) return"), offer.index("replaying = true"))
        self.assertLess(offer.index("replaying = true\n    renderPanel()"), offer.index("request('/api/runs/replay', { run_ids: runs })"))
        # Sent once, whatever comes back.
        self.assertEqual(offer.count("request('/api/runs/replay'"), 1)
        self.assertEqual(offer.count("replaying = false"), 2)
        self.assertIn("again.disabled = failed === 0 || replaying", script)
        self.assertIn("again.textContent = replaying ? 'Replaying…' :", script)
        # An unclear answer is not read as nothing done: the list is read again and the person is told.
        caught = offer[offer.index("} catch (error) {"):offer.index("const refused =")]
        self.assertLess(caught.index("replaying = false"), caught.index("await refresh().catch(() => renderPanel())"))
        self.assertLess(caught.index("await refresh()"), caught.index("if (REFUSED_WHOLE.includes(error.cause?.error)) throw error"))
        self.assertIn("some of these runs may have been replayed", caught)
        self.assertIn("The call was not sent again.", caught)
        self.assertIn("const REFUSED_WHOLE = ['invalid_input', 'forbidden']", script)
        self.assertIn("  let replaying = false\n  const state = {", script)

    def test_supervision_is_shown_without_its_sandbox_and_said_so(self):
        api = read("src/runs_replay_api.rs")
        tests = api[api.index("#[cfg(test)]"):]
        for name in ("under_supervision_the_owner_replays_each_run_the_supervised_way",
                     "under_supervision_nobody_else_replays_and_nothing_is_admitted",
                     "without_supervision_a_supervised_run_is_refused_alone_and_not_admitted"):
            self.assertIn(f"async fn {name}()", tests)
        for who in ('"an editor"', '"an owner who signed out"', '"no session"', '"an owner of another sign-in"',
                    '"an owner, with no sign-in set up"'):
            self.assertIn(who, tests)
        self.assertIn('assert_eq!(runs_held(&store), 2, "{who} had a run admitted");', tests)
        # The helpers that switch supervision on and sign a member in exist only in tests.
        self.assertIn("#[cfg(all(test, unix))]\n    pub(crate) fn on_for_tests() -> Config {", read("src/mcp_workflow.rs"))
        self.assertIn("#[cfg(test)]\npub(crate) mod test_members {", read("src/identity.rs"))
        limits = read("docs/RELEASE_READINESS.md")
        self.assertIn("No run of this suite\n  carries out a supervised tool step after such a replay", limits)
        description = json.loads(read("src/openapi.json"))["paths"]["/api/runs/replay"]["post"]["description"]
        self.assertIn("The call is not idempotent", description)
        self.assertIn("refused whole (403) for anyone else", description)

    def test_it_is_written_down_and_run_in_ci(self):
        self.assertIn("### Several runs are replayed by one call (Phase 176)", read("CHANGELOG.md"))
        self.assertIn("### Limits of replaying several runs at once (Phase 176)", read("docs/RELEASE_READINESS.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 176: several runs are replayed by one call"), guide.index("## Phase 175: a wait is ended before its time by a call"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Executions lists with filters |"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 176", row)
        self.assertIn("owner-confirmed removal and replay across matching pages", row)
        self.assertIn("Removal retains operational receipts", row)
        self.assertIn("python3 tests/studio_phase176_replay_runs_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn('api.call(base, "replayRuns", body={"run_ids": [admitted["run_id"], 987654]}, expect=200)', read("tests/studio_phase152_openapi_smoke.py"))
        self.assertIn('call(base, "/api/runs/replay", token=operator, method="POST", payload={"run_ids": [replay, 987654]})', read("tests/mcp_workflow_smoke.py"))


if __name__ == "__main__":
    unittest.main()
