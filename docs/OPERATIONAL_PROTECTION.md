# Operational protection

Audit of worker integrity, resource limits and data retention, done on
`consolidate/v0.1-editor` at `66d3961` (after the pull requests of Phases 47,
48 and 49). This page says what was found, what was changed, how each claim
was tested, what was measured, and what is still open.

SQLite `user_version` becomes 60 (the relay table gains the attempt's fencing
token). Workflows stay on schema-26. SQLite stays the default store.

A passing CI run is not the evidence here. Each finding below names the test
that reproduces the problem on the old code or shows the fix holding.

## 1. Findings

| # | Finding | Status |
| --- | --- | --- |
| A | A sign-in that raced a member's removal could leave that member with a live session. | Reproduced, fixed |
| B | Two `auth-entry --write` processes, or the CLI and the server, could lose each other's changes to the sign-in file. | Reproduced, fixed |
| C | A member change was applied even when its audit entry could not be written, and refused attempts left no trace. | Confirmed by reading, fixed |
| D | An owner demoted while their own change was waiting could still complete it. | Confirmed by reading, fixed |
| E | A revoked session kept receiving token streams (run tokens, chat, Arena) until they ended. | Confirmed by reading, fixed |
| F | A worker that lost its lease could keep writing live text, and its end marker, into the attempt that replaced it. | Reproduced, fixed |
| G | The worker's relay queue had no bound, drained without a batch limit and discarded write errors silently. | Confirmed by reading, fixed |
| H | Relayed text was deleted only when the next text was relayed: an idle system kept it indefinitely, and a backup copied it. | Confirmed by reading, fixed |
| I | The end of a stream waited a guessed time for relayed text, and in a mixed setup could miss the last of it. | Confirmed by reading, fixed |
| J | Expired cache entries stayed until that workspace's cache was next used. | Confirmed by reading, fixed |
| K | Workflow-mode chat could answer with the user's own prompt, depending on how the nodes were named. | Reproduced, fixed |
| L | "Audit events do not record the authenticated actor." | Refuted: they did, through the request actor set on every store call. The entry now also repeats the actor in its details. |
| M | "Cancel does not reach a separate worker process." | Refuted: the worker polls the run's state in the store. Covered again by the new smoke. |

Reproductions, on the code before this change:

- **A**: 400 removals raced by four sign-in threads left 187, 187 and 199 live sessions of the removed member in three runs. Test: `a_removed_member_never_keeps_a_session_from_a_racing_sign_in` (now 0, with no settling time).
- **B**: eight parallel `auth-entry mN editor --write` kept 3, 4, 4, 3 and 4 of 8 entries in five rounds. Now 8 of 8 (`tests/studio_phase50_identity_gate_smoke.py`).
- **F**: an overtaken worker's `delta` and `abandon` rows were stored and would have been republished. Now refused: `a_worker_that_was_overtaken_cannot_write_into_the_new_attempt`.
- **K**: a workflow whose model node is named `ask` (sorts before `start`) replied `go` to the message `go`.

## 2. What changed

### Members and sessions (`src/identity.rs`, `src/access_api.rs`)

- Sign-in verifies the token and issues the session while holding the member table's read lock. A member change swaps the table and revokes sessions while holding its write lock. The two can no longer interleave.
- Every member change runs under one edit lock inside the server and one advisory file lock (`<file>.lock`) shared with `reddington auth-entry --write`, so writers in other processes are serialized too.
- The acting owner is checked again under the edit lock, against the members as they are at that moment. A session that was revoked or demoted in the meantime gets `403`.
- The audit entry is written before the file is replaced, in the same store call. If it cannot be written, nothing changes: not the file, not the members, not the sessions. Refused and failed attempts are recorded too, with the actor, the outcome and the reason.
- Token streams end within half a second of their session being revoked. Ending a stream drops its receiver, which stops the work feeding it.

### Worker-to-server token relay (`src/run_token_relay.rs`, `src/token_streams.rs`)

**Fencing.** Every relayed row carries the step's `epoch`, the token the queue already raises on each claim. A row is stored only if, in the same transaction, it belongs to the step's latest attempt. Text also needs that attempt in good standing: lease not expired, step not cancelled, dead-lettered or waiting for a retry. End markers need only the epoch, so an attempt can always say it ended. The server fences by epoch a second time when it republishes, for rows that were valid when written and overtaken before they were read. Readers get a `node_begin` event when a new attempt starts, and the canvas clears the old text.

**Announcement in the claim.** In a `reddington worker` process, claiming a node that streams stores that attempt's `begin` row in the claim transaction itself. The announcement is atomic with the attempt.

**Bounded queue.** The worker holds at most 2,048 events and 1 MiB of text on their way to the store, and writes at most 256 rows per transaction. When the queue is full, new text is dropped and remembered per attempt; the next write carries a `gap` marker and readers get a `gap` event ("live preview is incomplete"). Markers are never dropped. This is the backpressure policy: the model call is never slowed and memory never grows; the live preview is what gives. The step's stored output does not pass through this queue and is always complete.

**Write failures.** A relay write that fails is retried twice (100 ms, 400 ms). Then its text becomes a gap, its markers are kept for the next write, and the failure is counted.

**Exact end of stream.** A finished run's stream ends once every attempt of that run that announced itself has said `done` or `abandon` and the server has read every row, or after 2 s. An attempt that was overtaken is not waited for. A run executed inside the server has nothing pending and does not wait.

**Stopping and dying.** A worker asked to stop hands over what it holds and marks its attempt abandoned (up to 2 s). A killed worker says nothing; the stream of its run still ends within the 2 s bound.

**Memory on the server.** Live text kept for late readers is bounded per node (32 KiB), in total (8 MiB) and by number of runs (512; the longest-silent unwatched run is evicted first). A slow reader that falls behind is told so with a `gap` event and does not hold others back.

### Retention (`token_streams::janitor`)

A janitor runs on a timer for as long as the server does, whether or not anything else happens, and once immediately at start:

- relayed text of finished runs is deleted two minutes after it was written; of runs that never finished, after one hour;
- cache entries past their TTL are deleted in every workspace;
- live text of unwatched runs is dropped from memory.

`reddington backup` never copies relayed text.

### One place for limits and counters (`src/ops_guard.rs`)

Limits are read once at start from the environment. A value that is not a whole number inside its range stops the start, in the server and in a worker: a typo never silently removes a limit.

| Variable | Default | Meaning |
| --- | --- | --- |
| `REDDINGTON_STREAM_QUEUE_EVENTS` | 2048 | Events a worker process holds on their way to the store |
| `REDDINGTON_STREAM_QUEUE_BYTES` | 1048576 | Bytes of text those events hold |
| `REDDINGTON_STREAM_BATCH_ROWS` | 256 | Rows per relay write |
| `REDDINGTON_STREAM_RETAIN_SECS` | 120 | Keep time of relayed text of finished runs |
| `REDDINGTON_STREAM_OPEN_RETAIN_SECS` | 3600 | Keep time of relayed text of runs that never finished |
| `REDDINGTON_STREAM_RELAY_BYTES` | 16777216 | Bytes of relayed text the store holds in total |
| `REDDINGTON_STREAM_RUNS` | 512 | Runs whose live text the server keeps in memory |
| `REDDINGTON_STREAM_BYTES` | 8388608 | Bytes of live text the server keeps in memory |
| `REDDINGTON_STREAM_IDLE_SECS` | 600 | Silence after which an unwatched run's live text is dropped |
| `REDDINGTON_STREAM_READER_WAIT_SECS` | 30 | How long, in all, a stream waits for a reader that is connected and not reading (1-3600): an answer sent as events to a caller of a published endpoint or a webhook, and since Phase 173 a run's live text on the canvas and the last event of a chat or Arena stream. After it the stream ends for that reader; the run and its records do not depend on it |
| `REDDINGTON_JANITOR_SECS` | 30 | Janitor interval |

`GET /api/system/health` has a new `protection` section: the limits in force, counters of what the guards refused or dropped since the process started, the relay's size and its store-wide totals (`rows_refused_stale`, `bytes_dropped_full`, `rows_purged`, which include what worker processes were refused), and what the server holds in memory for live readers. Numbers only.

## 3. The protection layer, and what future code inherits

No new service and no model call is involved. Every check is deterministic Rust at the point of use.

| Concern | Mechanism | New code gets it by |
| --- | --- | --- |
| Who may run a step | Lease, `epoch`, worker, deadline (`valid_lease`) | Using the queue: every claim is fenced |
| Who may write live text | Relay rows fenced by `epoch` in the store and again in memory | Publishing through `LiveAttempt` |
| Who may call an endpoint | Route policy closed by default (`access_roles::required_role`): a route nobody classified needs an owner | Adding a route: it is owner-only until classified |
| Who may still receive a stream | Session checked while streaming (`token_streams::sse`) | Returning streams through `token_streams::sse` |
| Member changes | One lock domain, audit before effect | Going through `Identity::edit_member` / `reload_members` |
| Runaway loops | Step attempts (3) and dead-letter queue, loop `max_iterations`, agent iteration limit, sub-workflow depth, error-workflow recursion guard | Being a node: the engine applies them |
| Token and cost budget | Provider and workspace budgets (Phase 23), reply cap of 32 KiB per call | Calling models through `workflow_model` |
| Tools and plugins | Permission modes, approvals inbox, MCP approval receipts, shell and file tools confined to the workspace directory | Registering in the tool registry |
| Outbound calls | SSRF protection, credential profiles that hold only variable names | Using the HTTP helpers |
| Secrets | `api_key_env` only; leak scan on health output; smokes scan the SQLite file | Never storing a value, only a variable name |
| Memory and storage | `ops_guard` limits, janitor, existing memory retention collector | Reading limits from `ops_guard` |
| Visibility | `ops_guard` counters in `/api/system/health`, audit log | Counting through `ops_guard::count` |
| Regression | Tests in section 4, in CI on every pull request | — |

## 4. Tests

| Where | What it shows |
| --- | --- |
| `src/identity.rs` (7 tests) | Sign-in against removal, role change and token rotation under contention: no stale session survives. Two owners acting at once: a demoted owner changes nothing. Audit or file failure: nothing changes. Eight outside writers plus server edits: nothing lost. |
| `src/token_streams.rs` (11 tests) | Epoch fencing in memory, idempotent duplicates, memory bounds and accounting, eviction, a flooded queue staying inside its limits (62 MiB offered, 256 KiB limit), failed batch handling, streams ending on revocation. |
| `src/ops_guard.rs` (4 tests) | Limits parse, out-of-range values refused. |
| `tests/durable/phase50.rs` (14 tests) | Store-level adversarial cases: overtaken worker, expired lease, cancel, retry, late batch after finish, forged epochs, writers racing a takeover, full relay, exact pending check, retention, what a purge leaves in the files, backup, upgrade from version 59, cache expiry, chat reply. |
| `tests/studio_phase50_identity_gate_smoke.py` | Real processes: eight parallel CLI writers; a viewer's stream cut on removal while the owner's continues; refused and applied changes in the audit log with actor and outcome; no token in the log. |
| `tests/studio_phase50_relay_protection_smoke.py` | Real processes: a worker frozen with `SIGSTOP`, declared dead, replaced, then woken (its rows are refused; the new attempt's text is exactly the model's answer); a worker killed with `SIGKILL`; a worker stopped with `SIGTERM`; a model faster than a 4 KiB queue (in one run: preview 4,000 of 30,000 bytes, gap of 26,000, stored output whole); chat through a worker process; retention after a restart and while idle; a mixed setup; a bad limit refused. |

The browser audit (`tests/studio_release_e2e.py`, 16 steps including the canvas interactions fixed in Phase 48) passes on this change.

## 5. Measurements

Release builds, one 4-vCPU cloud container, local mock model. `base` is `66d3961`. Each line is the range over the rounds run. These numbers describe this machine and these scripts; they are not a claim about other hardware.

**Queue runtime** (`tests/runtime_benchmark.py`, 20-node workflow, four rounds each):

| | base | this change |
| --- | --- | --- |
| Start until listening | 57–76 ms | 56–82 ms |
| 1 client: mean latency | 114–121 ms | 107–131 ms |
| 1 client: p95 / p99 | 138–143 / 142–145 ms | 119–151 / 128–188 ms |
| 1 client: runs per second | 8.2–8.7 | 7.6–9.4 |
| 8 clients, 4 workers: mean latency | 745–903 ms | 815–965 ms |
| 8 clients, 4 workers: p95 / p99 | 800–1030 / 816–1049 ms | 878–1190 / 883–1216 ms |
| 8 clients, 4 workers: runs per second | 8.8–10.7 | 8.2–9.8 |
| Server CPU (8 clients) | 14.9–17.8 s | 16.2–18.9 s |
| Server memory at start | 22.5–23.5 MiB | 24.5–25.5 MiB |
| Server memory after the 8-client load | 31.2–31.6 MiB | 32.5–33.6 MiB |
| Restart, verify and stop | 20–36 ms | 22–36 ms |

The ranges overlap everywhere except memory. No speed-up or slow-down of the queue can be claimed from these runs. Memory is about 2 MiB higher from the start and does not grow with load; the process usually has one more thread. Two of the four rounds of this change ran on an intermediate build that differed from the final one only in the relay path, which this benchmark does not use.

**Live text through worker processes** (`tests/streaming_benchmark.py --mode external`, 2 workers, 2 clients, 30 runs, 8,000-byte answer over 1 s, model's first chunk after a random 0–300 ms, three rounds each):

| | base | this change |
| --- | --- | --- |
| Time to first token, mean | 403–424 ms | 366–374 ms |
| Time to first token, p95 / p99 | 610–613 / 625–656 ms | 504–525 / 534–541 ms |
| Stream completion, mean | 1958–1970 ms | 1703–1718 ms |
| Stream completion, p95 / p99 | 2120–2138 / 2123–2160 ms | 1834–1894 / 1870–1949 ms |
| Previews delivered whole | 30 of 30 | 30 of 30 |
| Server CPU | 0.34–0.36 s | 0.35–0.39 s |
| Worker CPU (both) | 1.83–1.92 s | 1.65–1.85 s |
| Server peak memory | 24.4–24.6 MiB | 25.8–26.6 MiB |
| Worker peak memory | 17.4–17.6 MiB | 19.0–19.7 MiB |
| Relay rows written | 348–349 | 428–433 |

Streams end about 0.25 s sooner, because the end is now read from the store, not guessed. First text arrives 30–60 ms sooner on average when the model's first chunk comes at an arbitrary moment. With a model whose first chunk always comes at the same instant, the base's fixed read cycle happened to line up with it, and this change measured 16–29 ms later on average over three rounds (207–212 ms against 225–236 ms). About a quarter more relay rows are written, and each process uses about 2 MiB more memory.

**With local workers** (same script, `--mode local`): time to first token 244 ms against 236 ms mean, completion 1618 ms against 1610 ms. No difference. A server that runs its own workers writes nothing to the relay.

**Tokens.** This change makes no model call and changes no prompt. It does not reduce or increase token use; nothing here was measured as a token saving.

**Recovery.** A stream whose worker was killed ends 2.2–2.3 s after the run is cancelled. A frozen worker's step is taken over after the existing 15 s heartbeat limit (unchanged).

## 6. What deletion means here

- **Logical deletion**: the row is gone from the table. A purge does this.
- **Expiry**: the janitor does the logical deletion on a timer, without anyone asking.
- **Removal from the live database files**: the purge runs with SQLite's `secure_delete` (freed pages are overwritten with zeros) and then empties the write-ahead log when no other connection is holding it. The test `purged_text_is_no_longer_in_the_live_database_files` finds the text in the files before the purge and does not find it after.
- **Not claimed**: that the text is unrecoverable. Earlier backups, file-system or volume snapshots, the operating system's cache, and blocks a storage device has remapped are outside what this process controls. If a second process holds the database open, the write-ahead log is emptied at its next checkpoint, not at once.
- **Cryptographic erasure** (destroying a key so stored data becomes unreadable) is not implemented: the database is not encrypted at rest. See below.

Relayed rows hold model output. Reddington never writes a credential there, but it cannot know what a model chose to say, which is why they are short-lived and kept out of backups. The same text is, by design, stored durably as the step's output.

## 7. Open, and why

| Item | Why it is open |
| --- | --- |
| Encryption at rest | Needs a new dependency (SQLCipher or equivalent) and a key-management decision. Owner decision. Until then, protect the data directory with file-system permissions and disk encryption. |
| Keep times for chat, traces and the audit log | The mechanism exists since Phase 51 (section 8) and is off by default: nothing expires unless a keep time is set. Which keep times to run with is the owner's decision. |
| Retention of runs and step outputs | No keep time yet. Replay, run diff, dead-letter replay and chat traces read them, and more than twenty tables refer to a run; removing or blanking them needs its own design. |
| Limits per user or per agent | A workflow and the instance can cap what one run spends (section 9). Budgets (Phase 23) are per provider and workspace. Nothing caps a user or an agent across runs. |
| CPU and memory limits of helper processes | Model, sandbox and MCP helpers have time limits and output caps, not cgroup limits. |
| Anomaly detection | Counters are exposed; nothing alerts on them. |
| Transport encryption | The server speaks plain HTTP and is meant to sit behind a TLS proxy. Unchanged. |
| PostgreSQL | The optional PostgreSQL work lives on its own line of pull requests and is untouched. The relay and the janitor are SQLite code; they need a port when that line is merged. The pending multi-host gate is not affected or advanced by this change. |
| Hermes isolation gate | Untouched. Nothing here relaxes it. |
| Discord inbound, plugin signing, WASM plugins | As listed in `docs/RELEASE_READINESS.md`. |

## 8. History retention (Phase 51)

Phase 50 left history that never expires. Phase 51 adds keep times for the parts that can be removed without touching the run ledger. They are **off by default**: with no keep time set the janitor reads nothing and removes nothing, and the Studio remembers everything, as before.

| Variable | Range | What it removes once set |
| --- | --- | --- |
| `REDDINGTON_RETAIN_CHAT_DAYS` | 1–3650 | Chat threads that are not pinned, with their messages, that many days after their last activity |
| `REDDINGTON_RETAIN_TRACE_DAYS` | 1–3650 | Agent step traces, trigger history, notifications, channel messages, closed dead-letter entries, and Arena, eval and workflow test runs |
| `REDDINGTON_RETAIN_AUDIT_DAYS` | 1–3650 | Audit events |
| `REDDINGTON_RETAIN_RUN_DAYS` | 1–3650 | Since Phase 100: the input and outputs of runs, that many days after the run ended. The run itself stays listed (see "Run data" below) |
| `REDDINGTON_RETAIN_RUN_COUNT` | 1–10,000,000 | Since Phase 105: the input and outputs of runs, except for the runs that ended last, that many. Same removal as the line above; with both set, whichever comes first |

Rules, all deterministic and in `src/history_retention.rs`:

- **Never removed, whatever their age**: pinned chat threads; dead-letter entries still open; runs that have not ended. The rows of runs, steps and events are never removed either: a run past its keep time loses what it carried, not its place in the list.
- **Goes with its age, like the rest**: unread notifications, and the last result of a workflow test suite (its PASS/FAIL badge goes with the run that produced it). A fork of a removed chat thread stays, without its parent.
- **Bounded passes**: at most 2,000 rows per table per janitor pass, oldest first. A large backlog is cleared over several passes.
- **All or nothing, and audited**: the deletes of a pass and its audit entries are one transaction. Each workspace that lost rows gets one entry (`History retention`, actor `system`) with the number of rows per table and the policy in force. If the entry cannot be written, nothing is removed. The entry holds numbers only.
- **Same deletion as in section 6**: freed pages are overwritten and the write-ahead log is emptied; the same limits on what that proves apply.
- **Visible**: `protection.retention` in `/api/system/health` shows the days in force (`null` means kept for ever), with counters `history_rows_purged` and `janitor_failures`. The System Health panel shows a "History retention" line.
- A keep time that is not a whole number of days from 1 to 3650 stops the server from starting.

### Run data (Phase 100)

`REDDINGTON_RETAIN_RUN_DAYS` is a keep time for what a run carried, counted from when the run ended. It is off by default. The rules are in `src/run_expiry.rs`.

Since Phase 105 there is a second bound, `REDDINGTON_RETAIN_RUN_COUNT`: the runs that ended last, that many, keep what they carried. A run over the count is removed from in the same way and by the same code as a run past its days, so everything below holds for both. Every ended run counts, with or without content; a run that has not ended is not counted.

This is **removal of content, not of the run**. In the terms of section 6: the run is not logically deleted (it stays listed and can be opened), its content is physically overwritten in the live database files like every other retention delete here, and nothing is said about backups or copies made before.

| | |
| --- | --- |
| Removed | The run's input; the output and failure of every step; what other tables copied from them: batch slices, summaries of compare candidates, error and output summaries of node telemetry, steps and output of sub-workflow traces, summary and output of delegation traces, what was shown to and typed into a `human_input` form (the decision stays), the summary of a routine run, the run's agent step traces and any relayed model text |
| Kept | The run row (workflow, revision, state, start and end time, what started it, token counts, estimated cost); every step row (state, attempts, chosen branch); every event; the spend ledger that budgets read; permission gates and approvals |
| Left alone, whatever the age | Runs that have not ended (queued, running, paused on a form or an approval); a child run whose parent has not ended; a dead-letter run that has no entry in the dead-letter queue yet |
| Not covered by this keep time | Dead-letter entries, which hold their own copy of the input and are replayed from it (closed ones follow `REDDINGTON_RETAIN_TRACE_DAYS`, open ones stay); trigger history, notifications and chat messages that mention the run (their own keep times); session checkpoints, whether saved by hand or by a `checkpoint` node: a checkpoint keeps its own copy of the context it saved, and stays until it is deleted; files in the File Vault |

What follows from it:

- The run carries a `run.expired` event and `GET /api/runs/{id}` returns `expired_ms`, an empty `input` and `output`, and steps without output. Every other page that reads a run still opens.
- A replay of such a run is refused with 409 and says why; so is a new request that reuses its idempotency key, because whether it is the same request can no longer be told. A replay from the dead-letter queue still works: the entry has its own copy.
- Continuing from a checkpoint of such a run (Phase 86) is refused with 409: the outputs it would carry over are gone. The checkpoint is still listed.
- Run diff, the profiler and the timeline show the run's shape and timings, without content. Pinning data from it or reading its fields in the expression picker finds nothing.
- Counts, cost, analytics and monthly budgets do not change: nothing they read is removed.
- Passes are bounded (2,000 runs per pass, oldest first), audited (`"removed": {"runs": N}` per workspace, numbers only) and all or nothing with their audit entry, like the rest of this section.

Cost. Finding the runs that are due means reading the run table. To keep that cheap, a server process remembers how far its passes have come and an ordinary pass only looks at runs that ended after that point; every 120th pass (about once an hour at the default 30 s) and the first pass after a start look at every ended run. Measured with SQLite on the development container on 200,000 ended runs that had all expired already: about 11 ms for an ordinary pass and about 220–240 ms for a look at every run. During that time the pass holds the store. A run that was left alone when its turn came (a child of an open parent, a dead-letter run not yet in the queue) is therefore picked up by the next look at every run, up to an hour later.

Not included: keeping only the newest N runs, a different keep time per workflow or per outcome (n8n has both), and removing the rows of runs.

Tests: `tests/durable/phase100.rs` (5 tests: nothing changes without a keep time; what goes and what stays, with the removed text no longer in the live database files; runs something still reads are left alone and found later; bounded passes, oldest first; a pass that cannot be recorded changes no run) and `tests/studio_phase100_run_keep_time_smoke.py` (a real server left idle expires the run, every read route still answers, replay and a reused idempotency key are refused, the audit entry and the health report).

An audit log with a keep time is no longer a complete record. Operators who must keep an audit trail should leave `REDDINGTON_RETAIN_AUDIT_DAYS` unset or export the log (`/api/audit?format=csv`) before it expires.

Tests: `tests/durable/phase51.rs` (7 tests: nothing removed without a keep time; each keep time removes only its own old rows; pinned threads and open dead-letter entries stay; bounded passes; audit entry per workspace with numbers only; a pass that cannot be recorded removes nothing; removed text is no longer in the live database files) and `tests/studio_phase51_history_retention_smoke.py` (a real server: three janitor passes without a keep time change nothing; with keep times set, old rows leave while the server is idle, within the first janitor pass; the Studio's lists and audit log agree; bad values stop the start).

Cost: with no keep time set, none. With one set, each janitor pass runs one indexed-or-scanned read per covered table; this was not benchmarked on large tables. `chat_sessions`, `arena_runs`, `eval_runs`, `workflow_test_runs`, `channel_messages` and `dlq_entries` have no index on their age column, so on very large tables a pass scans them.

## 9. Run ceilings and the release gate (Phase 52)

**The risk.** A workspace budget warns per month and per provider. Nothing stopped a single run: a node that calls models in a loop (an agent's tool loop, a `loop` over many items, a crew with rounds) could spend the whole budget in one execution, and retries multiplied it.

**Ceilings.** A workflow may set `limits` (`max_tokens`, `max_cost_usd`, `max_steps`); the instance may set the same three for every run (`REDDINGTON_RUN_MAX_TOKENS`, `REDDINGTON_RUN_MAX_COST_CENTS`, `REDDINGTON_RUN_MAX_STEPS`). For each, the lower value applies, so a workflow can lower the instance's ceiling and never raise it. All are **off by default**: with none set, no run is stopped and the queue does no extra read.

| Variable | Range | Ceiling for every run |
| --- | --- | --- |
| `REDDINGTON_RUN_MAX_TOKENS` | 1–10,000,000,000 | Model tokens, prompt plus completion |
| `REDDINGTON_RUN_MAX_COST_CENTS` | 1–100,000,000 | Estimated model cost, in US cents |
| `REDDINGTON_RUN_MAX_STEPS` | 1–100,000 | Step executions, retries included |
| `REDDINGTON_RUN_MAX_SECONDS` | 1–604,800 | Seconds from when the run is asked for until it ends, waits included (Phase 103; in a workflow, `limits.max_seconds`) |
| `REDDINGTON_WEBHOOK_FILES_AT_ONCE` | 1–64 | Calls to webhooks that take files whose bodies are in memory at once; not a run ceiling, listed here with the other limits (Phase 156) |

**Where they are enforced** (`src/run_limits.rs`). Both checks are plain arithmetic in Rust; no model is asked anything.

- *At the model call.* Every call goes through `workflow_model::dispatch` or `dispatch_stream`. Inside a workflow step these ask the step's meter first. A call whose prompt would pass the token ceiling, or that comes after the cost ceiling was reached, is refused with `Failure::LimitExceeded` and never reaches the provider. The meter starts from what the run, sub-workflows included, had spent when the step was handed out.
- *At the queue.* A step that calls models is not handed out once its run is at the token or cost ceiling; no step is handed out at the step ceiling. A step in which a call was refused settles as a stopped run whatever the node returned: an agent that falls back to a local reply, or a router that tries its next provider, cannot turn a refusal into a success. A stopped run is dead-lettered with `run_limit_tokens`, `run_limit_cost` or `run_limit_steps`; it is not retried, even on a node that retries every failure, and takes no on-error branch.
- *A dropped call (Phase 103).* A call in progress when its step is dropped (the run was cancelled or stopped at its time ceiling) is counted as it goes: its prompt, and for an `llm` node the text received by then (`DroppedCall` in `src/workflow_model.rs`). A call that fails by itself is not counted, as before.
- *What is stored.* What an attempt spent is written in the transaction that settles the step, fenced by the same lease check as the step itself, so an attempt that lost its lease stores nothing. A step dropped because its run was cancelled stores its spend separately.

- *The time ceiling (Phase 103).* A run past `max_seconds` is handed no further step, and a check on a timer of its own (once a second, in the server, in a `reddington worker` process and in `reddington run`) stops runs that are not at the queue: a run asleep in a wait node or waiting for a person, and a run in the middle of a step. The step in hand is settled with `run_limit_time`; the worker that holds it sees the run has ended within a third of a second and drops the call, as it does for a cancelled run. Pending waits, human tasks, approval gates and sub-workflow runs are cancelled with it. The check reads the open runs through the index on their state and remembers each revision's ceiling, so with no run open it is one indexed read a second.

**What the numbers are.** Tokens are the cost tracker's estimate (four characters a token) over the prompt sent and the text received, not the provider's own count. Cost uses the provider's configured rates and is zero for local providers. The ceilings are therefore exact against the estimate, not against the provider's bill.

**How far a run can pass a ceiling.** A call is refused when its prompt would pass the token ceiling; the completion of the last admitted call is not known in advance, so a run can end above the ceiling by that completion. Calls that one step makes at the same time (crew members, compare candidates) are each admitted against the spend when they start. Steps of the same run on parallel branches each start from the spend recorded when they were handed out. Sub-workflow runs are separate runs with their own ceilings; what they spend counts against the parent when the parent's next step is handed out.

**Release gate** (`src/release_gate.rs`). A published workflow ran its newest saved revision, tested or not. With `require_tests` on, its API, app page and OpenAI-compatible endpoint run the newest revision whose whole test suite passed. A test run counts when it recorded its revision, ran every test the workflow has now, ran after each was last edited, and failed none. With no such revision, publishing with the gate on and calls to the app are refused with the reason. Off by default. Test runs of a gated workflow are exempt from the trace keep time of section 8.

**Tests.** `tests/durable/phase52.rs` (11 tests): a run at its token ceiling gets no further model step; a step with a refused call stops the run whatever the node returned; a ceiling is never retried or routed around, also on a node with retries and continue-on-error; steps that spend nothing finish after the ceiling; the step ceiling counts retries; spend is stored only for the attempt that settles, and a stale attempt stores none; sub-workflow spend counts against the parent, two levels deep; ceilings are validated and optional in the document; a gated app serves the newest revision that passed, through a failing run, a partial run, a run without a revision and an edited test; retention keeps a gated workflow's test runs; a version 60 database is upgraded in place. Unit tests in `src/run_limits.rs` cover the meter, cost for cloud and local providers and the lower-of-two rule. `tests/studio_phase52_run_ceilings_smoke.py` runs a real server against a stand-in provider: a `loop` of six model calls under a ceiling that fits three sends exactly three; an agent whose prompt does not fit sends none and the run stops although the agent produced a fallback reply; the instance ceiling overrides a higher workflow ceiling; a bad instance value stops the start; and the release gate holds callers on the tested revision over HTTP.

**Not exercised end to end.** The cost ceiling against a paid provider: a cloud provider must use an https URL, so the smoke test cannot charge for a call. Cost is covered by the unit and store tests.

**Cost of the feature.** With no ceiling set: one in-memory counter update per model call, and one row written per step that made a model call (in the transaction that already settles the step). With a ceiling set: one more read per step handed out. Not benchmarked separately; the runtime benchmark of section 5 uses nodes that make no model call and write no such row.

## 10. Agent sandboxes per run (Phase 53)

**Risk.** An agent with `shell_run` ran `sh -c` as the server's own user. With the server's permissions it could read the SQLite database (every workspace's runs, chats and credential names), read the server's environment through `/proc`, where the API keys named by `api_key_env` live, read or change another agent's files in the one shared folder, and leave processes running. The tool was off by default and needed `full_access`; nothing else stood between a prompt-injected agent and the rest of the instance.

**What changed** (`src/sandbox.rs`, `src/agent_runtime.rs`, `src/agent_tools.rs`, `src/sandbox_api.rs`).

- A sandbox is a row of `agent_sandboxes` (key, workspace, run, slot, level, bytes, last use). The slot is unique in the table and decides the Linux user id (`REDDINGTON_SANDBOX_UID_BASE` + slot), so two live sandboxes never share a user. With all 1000 slots taken, opening another is refused.
- `shell_run` in a sandbox runs through `setpriv` as that user with its group, no supplementary groups, `no_new_privs`, and empty inheritable and bounding capability sets; where the server may, inside new mount, process and IPC namespaces (`unshare`) with private `/tmp`, `/var/tmp` and `/dev/shm`, its own `/proc`, and optionally an empty network. The command is passed as an argument, never spliced into the wrapper's shell text. The process ceiling (256) counts that user's processes only.
- The server's own file tools still run as the server. For a sandbox they hold the sandbox's lock, run only when no process of the sandbox's user is alive, refuse symbolic links that leave the folder (as before), refuse a path the sandbox's user does not own and a file with a second name (a hard link to someone else's file), and hand what they write to the sandbox's user.
- One file lock per sandbox, taken before its row is read, serialises its tool calls across worker processes. Removing a sandbox takes the same lock and keeps it until the row is gone, so a user id is never given to another sandbox while a tool call still uses it.
- After every command, whatever the sandbox's user still runs is killed before the lock is released: a background or detached process does not outlive the call.
- `REDDINGTON_SANDBOX_REQUIRE` refuses `shell_run` below a level; the level offered is found once at start by trying it, and is reported, not assumed.
- The database file is created and reset to `0600` at every start, and the file vault folder to `0700`: Unix permissions are what keeps a sandbox's user out.
- The janitor removes sandboxes idle past `REDDINGTON_SANDBOX_IDLE_HOURS`; it runs on its timer, with the server idle.

**Tests.**

| Claim | Test |
| --- | --- |
| A sandbox's command cannot read or write the database, read the server's environment, read or list another sandbox, signal the server, or keep privileges | `tests/studio_phase53_session_sandbox_smoke.py`, as root (`adversarial`) |
| Nothing a command started is alive when the call returns, a fork loop included | same, `links` and `forks` |
| The server's file tools do not follow a sandbox's links to the database, another sandbox or `/` | same, `links` |
| They touch only what the sandbox's user owns, and no file with a second name | `sandbox::tests::the_servers_file_tools_touch_only_what_the_session_owns` |
| Past its disk allowance a sandbox neither runs nor writes | smoke, `disk` |
| With the network off a command reaches nothing; its `/tmp` and process list are its own | smoke, `netoff` (only where namespaces are offered) |
| A sandbox under `/tmp` still sees its own folder | smoke, `neton` |
| One slot per sandbox, reused after removal, never shared when all are taken | `tests/durable/phase53.rs` |
| Without root, isolation is `none`, and requiring `user` refuses the shell | smoke, `required_level` |
| An idle sandbox is removed with no request in flight | smoke, `idle_cleanup` |
| A version 61 database is upgraded in place | `tests/durable/phase53.rs` |

CI runs the smoke twice: as the runner's user, and as root for the adversarial half. Locally it passed as root with `namespaces`, as root with `unshare` made unavailable (`user`), and as an unprivileged user (`none`).

**What it does not do.**

- It is separation by Unix users and namespaces on one kernel, not a virtual machine: a kernel vulnerability reachable from an unprivileged process is outside it. The pending Hermes isolation gate is not closed by this phase.
- At `user` level a command can still read whatever any user of the machine may read (world-readable files, other containers' bind mounts with open modes), write to world-writable places such as `/tmp`, and use the network. Keep `.env` files and keys at mode `0600`.
- No memory limit and no CPU share: there is no cgroup. A command is bounded by CPU seconds, file size, process count and its 1–60 s timeout.
- The disk allowance is checked between tool calls, not enforced by the kernel: one command can pass it by what it writes within its own limits, after which the sandbox is refused further work.
- At `none` (server not root) a sandbox is a folder and nothing more.
- The agent's file and shell tools use it, and since Phase 56 a chat thread's harness (section 13). The `code` node, the operator-run Hermes route and stdio MCP servers run as before.
- A run's sandbox belongs to the run; a chat thread has its own, kept with the thread.
- Removing a sandbox deletes its files in the ordinary way (`unlink`); nothing is overwritten.

No benchmark was run for this phase: with the default scope nothing on the tool path changes, and a sandboxed call adds two short child processes and a walk of the sandbox's folder, which was not measured.

## 11. Compute hosts over SSH (Phase 54)

**Risk.** Letting agents use another machine means the server holds a key that runs commands there. What could go wrong: the key or its path leaking into the database, an answer or a log; an agent reaching the machine whenever it likes, or for as long as it likes; a machine in the middle answering in the host's place; a registered value being read by `ssh` or by the remote shell as an option or as more commands; work left running on the host after anyone stopped watching; and a shared temporary folder letting a local user swap the host key the server trusts.

**What changed** (`src/compute.rs`, `src/compute_api.rs`, `src/agent_runtime.rs`, `src/agent_tools.rs`).

- A host stores a name, an address, a port, a Unix user, a folder, the NAME of the variable holding the key file's path, and the host's public key. The path is read from the environment at each call; the key is read only by `ssh`. A draft with an unknown field, or a path or key where the name goes, is refused.
- Host, user and folder are limited to plain characters; none may start with `-`; the host is passed to `ssh` after `--`. The agent's command travels as one quoted word to `sh -c` on the host, whatever the user's login shell is.
- `ssh` runs with no configuration file (`-F /dev/null`), no agent, no password or keyboard prompt, no forwarding, an empty environment, `StrictHostKeyChecking=yes`, no global known-hosts file, and a known-hosts file that holds one line: the pinned key. That file is created with `O_EXCL` and mode `600` inside a folder created with mode `700` for that one call, and removed when the call ends, however it ends.
- Scanning a host's key stores nothing. A person confirms the fingerprint; only then is the key saved. A session is refused on a host without a pinned key, and the host is reached with that key before the session opens.
- A session is opened only through the API by a signed-in person (editor or owner); the agent tools can list, ask and use. One active session per host is enforced by a unique index, not only by code. Each use checks, in one transaction, that the session is active, inside its time and its idle allowance, and that the host is enabled.
- A host's address, port, user, key or folder cannot change, and the host cannot be removed, while it has an active session.
- Ending a session marks it ended first, then stops its jobs on the host by process group, and records the host's confirmation (`cleaned_ms`). Sessions ended without it are retried by the janitor for an hour — this is what covers a server that went down between the two steps. Before signalling, the host checks that the process id still carries the session's tag in its environment, where `/proc` shows it, so an id the system gave to another process since is left alone.
- A failed connection is reported in fixed words chosen from what `ssh` printed; its own output, which can name the key file, is never repeated.
- Routes: registering, scanning and testing a host need the owner; sessions need an editor; reading needs a viewer. A session is reachable only with its workspace.

**Tests.** The smoke runs against a real `sshd` started on the runner, with keys made for the test.

| Claim | Test |
| --- | --- |
| A key, a path, an option-like host, a user or folder with shell characters, or an unknown field are refused | `tests/studio_phase54_ssh_compute_smoke.py`; `compute::tests::a_host_is_plain_names_and_never_a_key` |
| The scanned fingerprint is the one `ssh-keygen` prints for the host | smoke; `compute::tests::fingerprints_match_what_ssh_prints` |
| Pinned to another key, the host gets no test and no session | smoke |
| Without a session no command, push or pull reaches the host; a request is not a session | smoke (`nosession`); `tests/durable/phase54.rs` |
| An agent's request is held to the host's ceiling, and only a person's grant opens it | smoke; `tests/durable/phase54.rs` |
| Outside `full_access`, `compute_run` is refused before the host is reached | smoke (`careful`) |
| Quotes and substitutions in a command reach the host's shell as written; the server's environment does not travel | smoke (`work`) |
| Push and pull stay inside the session's folder and the agent's workspace | smoke (`work`) |
| Stopping a session stops its detached job and a command that had not returned | smoke |
| An idle session, and one past its time, end with the server idle, and their jobs stop | smoke |
| A server stopped with a session open ends it at the next start and stops its job; an unconfirmed cleanup is retried | smoke; `tests/durable/phase54.rs` |
| A session of another workspace is not found | smoke |
| A key file others can read is reported without its path; `ssh` output is never repeated | smoke; `compute::tests::a_failed_connection_never_repeats_what_ssh_printed` |
| The known-hosts file is private to the server and unique per call | `compute::tests::the_pinned_key_is_written_where_no_other_user_can_reach` |
| The key, its path and the server's environment are in no API answer, audit entry or database file | smoke |
| The owner registers hosts; editors open sessions | `access_roles::tests::the_owner_registers_compute_hosts_and_editors_open_sessions` |
| A version 62 database is upgraded in place | `tests/durable/phase54.rs` |

Locally the smoke passed as root and as an unprivileged user; CI runs it as the runner's user.

**What it does not do.**

- Nothing isolates the command on the remote machine: it runs as the registered user with all that user may do there, and it has the network that machine has. A dedicated user without `sudo` is the control.
- A process that leaves its job's process group on purpose (a double fork with a new session) is not stopped when the session ends. Where the host has no `/proc`, a reused process id could be signalled.
- If the host stays unreachable for an hour after a session ended, its jobs are left to a person; the session then shows no `cleaned_ms`.
- Sessions end on the janitor's timer in the server process. While the server is down nothing ends; it catches up at the next start.
- The session's folder on the host is not deleted when the session ends.
- An agent with `shell_run` on the Reddington server itself, in the shared folder, runs as the server's user and can read the key file like the server can. Use agent sandboxes at `user` level or higher (section 10) when both are enabled.
- The time limit is the only budget: this is the owner's machine, so there is no price and no spending ceiling here. Those belong to the next phase (a provider account).
- The GPU listing was checked against sample `nvidia-smi` output, not against a machine with a GPU: none was available here.
- No dedicated canvas node: a workflow reaches a host through an agent node's tools.

**Measured.** One call opens one SSH connection. An empty command to the same machine through `POST /api/compute/sessions/{id}/run` took 224–228 ms (median of 40 calls, two rounds, release build, 4 vCPUs); the 95th percentile was 250 ms. No connection is kept open between calls; that was not tried. No model tokens are involved.

## 12. GPU rental on the owner's provider account (Phase 55)

**Risk.** Renting a machine spends the owner's money through the owner's API key. What could go wrong: the key stored or shown; an agent renting by itself, or a person approving one price and getting another; a ceiling that is passed; an instance that outlives its session because a destroy call failed, the server restarted, or two code paths raced; the key travelling to another site; SSH going to an address a compromised or mistaken API answer chose; a new machine's host key accepted without anyone having seen it.

**What changed** (`src/compute_rental.rs`, `src/compute_rental_api.rs`, `src/compute_api.rs`, `integrations/http_request.py`).

- A provider stores the NAME of the key's variable, a manifest of three calls, a price and two ceilings. The manifest is refused when it is not `https`, carries credentials or a query in its address, uses a placeholder other than `{{id}}`, `{{name}}` and `{{minutes}}`, has a path that climbs, a `status` or `destroy` that names no instance, or text that looks like a secret. The key is put on the request by the HTTP helper from its own environment; it does not pass through the server's request data.
- The only call that creates a rental is `POST /api/compute/rentals`, by a signed-in editor or owner. It must carry the amount of the card that was read; a different amount is refused. The amount compared with both ceilings is the session's minutes plus the start allowance at the declared price. Both ceilings are mandatory. The monthly amount is recomputed from the rentals' own rows.
- One instance per provider is a unique index over the states `creating`, `running` and `destroying`, not only code.
- No session exists while the instance starts. It opens only after the address passed the checks below and the machine answered SSH with the registered user and key. A provider's host cannot be edited, scanned into, granted a session or removed through the plain host routes.
- The address a provider reports must be a plain host name or IP address (it is passed to `ssh` after `--`), and not private, loopback or link-local. A reported price above the approved one, a reported address that fails the check, a state in `gone_values`, or no SSH within the start allowance destroy the instance and fail the rental.
- An instance id is accepted only as plain characters, because it is put into request paths.
- Ending the session, by any path, marks the rental `destroying` and sends the destroy call. `destroyed` is recorded only when the provider answers 404 or a gone state after the call. Until then the janitor repeats the call on every pass, the provider stays busy, and the row and the API say that it is not confirmed and still counting. The confirmation is recorded once even when two passes ask at the same time.
- A rental found `creating` after a restart is resumed when its instance id is known. When it is not known, Phase 95 marks it `unconfirmed` with the label to look for at the provider. A person's stop is refused for the seconds the create call is in flight, because stopping then would leave an instance nobody holds the id of.
- A rental found `running` without an active session is destroyed by the janitor. A request that is ending a session holds a guard, so the janitor does not do the same work at the same time.
- The HTTP helper drops credential headers when a redirect leads to another origin, and refuses a redirect to a private or loopback host unless private hosts are allowed. This applies to every node that uses it.

**Tests.** The smoke runs a stand-in provider API on the runner, and a real `sshd` as the rented machine.

| Claim | Test |
| --- | --- |
| A key where a name goes, a key inside the manifest, a path that climbs, a destroy that names no instance, a private address, an unknown field are refused | `tests/studio_phase55_gpu_rental_smoke.py`; `compute_rental::tests::a_manifest_is_three_plain_calls_and_holds_no_key` |
| The provider is not called before an approval, nor by an agent's request | smoke |
| An approval above the session ceiling, above the monthly ceiling, or for another amount than the card's is refused | smoke; `tests/durable/phase55.rs` |
| The ceilings count the start allowance; a failed rental counts nothing; a new month starts at zero | `tests/durable/phase55.rs`; `compute_rental::tests::prices_and_months_add_up` |
| One instance per provider, also while a destroy is owed | smoke; `tests/durable/phase55.rs` |
| The approved rental opens the session the agent asked for, on the machine the provider reported, and the agent's tools work there | smoke |
| Ending the session stops its job and destroys the instance; the host forgets the address and its key | smoke; `tests/durable/phase55.rs` |
| A provider that refuses the destroy is asked again until it confirms; the rental keeps counting | smoke; `tests/durable/phase55.rs` |
| A higher reported price, or an option-like address, destroy the instance and open no session | smoke; `compute_rental::tests::a_reported_address_is_checked_before_ssh_goes_there` |
| A refused create leaves nothing owed and nothing counted | smoke |
| A redirect to another origin does not receive the key | smoke |
| Stopping an instance that is still starting destroys it and closes the waiting request | smoke; `tests/durable/phase55.rs` |
| A server stopped while an instance starts resumes it without creating a second one; one stopped with a session open keeps the rental tied to it | smoke |
| A session being ended is not also ended by the janitor | smoke, 4 runs of a variant that failed 3 of 3 before the guard |
| The API key, the SSH key and its path are in no API answer, audit entry or database file | smoke |
| The owner describes providers; editors approve and stop rentals | `access_roles::tests::the_owner_describes_rental_providers_and_editors_approve` |
| A version 63 database is upgraded in place | `tests/durable/phase55.rs` |

**What it does not do.**

- No real provider was called. The manifest form was designed from the common shape of such APIs (create, read, delete an instance); a provider that needs a multi-step create, an operation id to poll, or a signed request does not fit it yet.
- Amounts are the declared price times time. The provider's bill can differ: minimum billing periods, storage, network, taxes, a price that changed. Only a reported price above the declared one is caught, and only when the manifest names where it is reported.
- The ceilings bound what an approval commits to up to the moment the destroy is asked for. A provider that does not confirm the destroy keeps costing beyond them; Reddington keeps asking and says so, and cannot do more.
- If the server stops during the create call, or the provider creates an instance and its answer is lost, the instance exists with no id recorded here. The rental says which label to look for.
- While the server is down nothing ends and nothing is destroyed.
- The host key of a new machine is trusted on first contact with the address the provider's API reported. Someone able to answer in that address's place at that moment, with a machine that accepts the owner's public key, would be trusted for that instance.
- The monthly ceiling counts only rentals made through Reddington, in UTC months.
- Editors can approve inside the owner's ceilings. There is no per-person ceiling.
- No dedicated canvas node: a workflow reaches the machine through an agent node's compute tools.

**Measured.** Nothing was timed for this phase: the stand-in provider answers instantly, so start and destroy times here say nothing about a real one. A rental adds one row and three or more HTTP calls through the existing helper (one process per call). No model tokens are involved.

## 13. Harness sessions in chat (Phase 56)

**Risk.** A coding harness is a third party's program that reads prompts, calls a model and then reads files and runs commands. Started by the web process it would run with the server's permissions: the database, every `api_key_env` value in the server's environment, other threads' files. A request could try to choose which program runs. Its output is untrusted text shown in a browser and stored. It can run for a long time, leave processes behind, or never answer.

**What changed** (`src/harness.rs`, `src/harness_api.rs`, `src/studio_chat_api.rs`; decision in ADR 0024).

- The programs are the operator's: a file named by `REDDINGTON_HARNESSES`, read once at start and validated (absolute paths, no secret-shaped text, ids and variable names well formed, `hermes_acp` reserved). No request carries a command, a path or a variable name, and `/api/harnesses` shows neither commands nor values.
- A turn runs in the thread's sandbox (section 10), keyed by the thread's id: its folder, and on a root server its own Linux user and namespaces. The environment is cleared and holds `PATH`, `HOME`, `TMPDIR`, `LANG` and the variables the file names.
- `REDDINGTON_HARNESS_REQUIRE` defaults to `user`. The check is made before a turn is claimed and again before the program starts; a server that is not root refuses with the reason unless the operator set `none`.
- The client's capabilities are empty: the harness cannot ask the server to read a file, write one or open a terminal. Such requests are answered with an error.
- Permission requests follow the thread's mode. Only an `allow_once` or `reject_once` option is ever selected; when a harness offers only a standing grant, the answer is `cancelled`. The card sent to the browser has the tool's title and kind and the options' names, not their ids, and an answer is accepted once, for the request that is waiting.
- One turn per thread, held in the server process. A turn has a time limit (`turn_seconds`), a 60 s handshake limit, a 1 MiB line limit and a 32 MiB limit on what the harness may send. At the end, on cancel, on error and when the client goes away, the process group is killed and then everything the sandbox's user still runs.
- Text from the harness is treated as data: terminal codes and control characters are removed, credential-shaped strings and the exact values of the variables it was given are replaced by `[redacted]`, in the stream and before storing. The harness's own session id is stored and never serialized.
- Thread sandboxes are exempt from the 24 h rule for runs. They are removed with the thread, when their thread no longer exists, or after `REDDINGTON_HARNESS_IDLE_DAYS`; the janitor does the last two on its timer, with the server idle.
- Changing a thread's mode is written to the audit log.

**Tests.**

| Claim | Test |
| --- | --- |
| The API shows no command and no value; an undefined or missing harness is not ready and runs nothing | `tests/studio_phase56_harness_chat_smoke.py` (`chat`) |
| Text arrives while the harness is still writing; the next turn reopens its session | same |
| `manual` waits for a person, `plan` refuses, `auto` asks only about running things, `full_access` allows; a standing grant is never selected | same; `harness::tests` |
| While a turn runs: a second message, a mode change, deleting the thread and removing its sandbox answer 409 | same |
| A value the harness was given and a key-shaped string do not reach the stream, the stored message or the database file | same; `tests/durable/phase56.rs` |
| Stop ends the harness and keeps its text; a crash ends the turn and the thread goes on; a reply too long is cut; a turn past its time is ended | same |
| A process the harness detached is dead after the turn | same, as root |
| From inside its sandbox a harness cannot read the database, the harness file, another thread's files or the server's environment, and runs as a user of its own | same, as root (`attack`) |
| An idle or orphaned thread sandbox is removed with no request in flight; a run's rule does not take a thread's sandbox | same (`janitor`); `tests/durable/phase56.rs` |
| A server that is not root refuses a harness by default; a bad harness file stops the start | same (`refusals`) |
| A version 64 database is upgraded in place | `tests/durable/phase56.rs` |
| File and line parsing, modes, scrubbing, quoting | `harness::tests` (5 unit tests) |

CI runs the smoke twice: as the runner's user with `REDDINGTON_HARNESS_REQUIRE=none`, and as root for the isolation half. Locally it passed as root (level `namespaces`) and as an unprivileged user (level `none`); level `user` alone was not run for this phase. A headless browser check of the thread controls, the request card and Stop passed and is not part of CI.

**What it does not do.**

- Only a stand-in harness was run. No real harness (Claude Code, Codex or another ACP adapter) was installed, so nothing here says how one behaves: which requests it makes, how it resumes, what it needs on disk or on the network.
- A permission request is the harness's cooperation. A harness that does not ask is limited by the sandbox and by nothing else; the mode is not a control.
- The pending Hermes isolation gate is not closed. This is separation by Unix users and namespaces on one kernel, with no cgroup: no memory limit, no CPU share.
- With `REDDINGTON_HARNESS_REQUIRE=none` a harness runs as the server's user: it can read the database and the server's environment, and a process it detaches can outlive the turn.
- A variable given to a harness can be read, printed to a file or sent over the network by what the harness runs. Redaction covers the stream and the stored reply, not what a harness does with a key.
- Redaction is pattern matching: known key prefixes, `Bearer`, `api_key=`, `authorization:` and the given values. A secret in another shape passes.
- A harness's model calls are not metered or capped here: no token ceiling applies to a chat turn.
- The turn registry is in the server's memory: after a restart a thread is free again and its harness was killed with the server (same process group rules; at level `none` a detached child can survive).
- Editors can run a harness and answer its requests; there is no per-person rule.

**Measured.** Nothing was timed: the stand-in answers at once, so turn and start times here say nothing about a real harness. A turn adds one sandbox lock, one row update and one process start.

## 14. What the whole-codebase review changed, and what it left (Phases 63 and 64)

Fixed, with a test for each: see `CHANGELOG.md` under Phase 63 (runtime) and Phase 64 (security). The points below are the ones that change what this document claims.

- **The code node is not an operating-system sandbox.** It is a Python process with an empty environment in which the script is checked before it runs, sees only copies of seven modules, and in which the interpreter refuses files, processes, the network and imports (`studio/code_sandbox.py`). Each of the three was tested alone. A flaw in CPython itself, or a way out that none of the three anticipates, would give the script the rights of the server's user. Running code nodes in the per-session sandbox of section 10 would close that; it is not done.
- **File tools and links.** A link is refused when what it points at is outside the session's folder or does not exist. The check and the write are still two steps: a process running in the same sandbox at the same moment could swap a folder for a link between them. Closing that needs `openat`-style calls that the standard library does not offer; it would take a small dependency, which is the owner's decision.
- **Outbound addresses.** The `http` and `web_extract` helpers connect to the address they checked. Through an HTTP proxy the proxy resolves the name, so there the check is the one made on the name before the request. MCP servers over HTTP are reached at whatever address their owner configured.

Open, found by the review and not yet fixed:

| Finding | Why it is open |
| --- | --- |
| Attachments named by file id in a workflow run are read from any workspace | Needs the run's workspace passed to the model, agent and router steps; chat is fixed |
| A credential profile's `base_url` is not compared with the address of the request that uses it | A node's author chooses both; a mismatch should at least be a warning in the editor |
| Installing an MCP preset that runs over stdio starts `npx -y <package>` at once | Should install without starting, and pin a version |
| An unconfirmed GPU rental creation is booked as failed at no cost | Phase 95: fenced and estimated until owner attestation; historical rows remain unchanged |
| A harness's output is searched for secret values chunk by chunk | A value split across two chunks is not hidden; needs a rolling window |
| Python code nodes run while the store lock is held | A slow script delays every other request for up to its timeout |
| Workspace bundle and package imports are not atomic | A failed import can leave part of itself behind |

### Phase 95: uncertainty and reconciliation

SQLite 66 stores `reserve_usd`, `reconciled_ms` and `reconciled_by`; an ambiguous create or a restart before a usable instance id is recorded fences the provider as `unconfirmed`. The same provider cannot be rented, edited or removed while fenced. No automatic retry of create is made. The estimate is at least the approved ceiling before the destroy is requested, or elapsed time at the declared price if greater. It is not the invoice or a true external spend cap; older failed records cannot be reliably reclassified and must be checked by label. The explicit refusal statuses 400/401/402/403/404/405/422 retain the prior assumption of no instance, and construction errors never send a request. The owner must check the provider console and attest the exact label and absence; this is persisted as `reconciled`, distinct from provider-confirmed `destroyed`. Test coverage is against a fake provider only, including a simulated instance whose id is withheld, restart, fencing and authentication.

## Phase 113 — Independent Git projects for ACP threads

The optional `repository` object in an operator's `REDDINGTON_HARNESSES` entry has exactly two fields: `bundle` (absolute local Git bundle file) and `commit` (40 lowercase hexadecimal SHA-1 characters). For example, the operator creates a bundle from an approved local checkout with `git bundle create /srv/approved/project.bundle HEAD` and reads the commit using `git rev-parse HEAD`. No HTTP route takes these fields, credentials, commands, or paths. The bundle must be content-reviewed and readable by the sandbox UID, outside the sandbox's private temporary mount points; its canonical path and every ancestor must be root-owned and not group/world writable. It is intentionally shared as a read-only seed; it must not contain other users' private code or secrets.

A thread with this setting requires user or namespace isolation, even if the general harness minimum is `none`. On first use, the supervisor records a preparing row linked to the sandbox in SQLite. A child under the sandbox UID, with an empty inherited environment, disabled system/global Git config and hooks, local file protocol only and no recursive submodules, initializes an independent repository in `project`, fetches the bundle HEAD, checks that it is the exact approved commit, and creates `reddington-chat-<thread suffix>`. No remote is configured; the temporary fetch metadata is removed. The setup is bounded by 60 seconds, can be cancelled with the turn, and is checked against the sandbox's disk allowance before opening ACP. It is not a kernel disk quota or memory cgroup.

On later turns the supervisor does not run Git over the harness-controlled repository. It checks the directory and its independent .git directory and ownership, then starts the harness with the project cwd (including session/new and session/load); HOME is still the sandbox root. It never resets commits or edits. A mismatched seed, failed setup, missing directory, or symlink refuses the turn and requires explicit sandbox removal. Removing a Git sandbox cascades its preparation row and clears the obsolete ACP session id; the next turn prepares it anew. The Studio reports the branch created at preparation and preparation state, not the harness's current checked-out branch. It does not expose the configured bundle path in normal API metadata.

Validation target: Rust seed, thread id and migration tests, and a root smoke using real local Git and a fake ACP peer across two sessions, restart, bad commit, malformed cwd and reset. No external account, provider, real harness, remote Git sync, arbitrary setup/teardown scripts, shared worktree, or new network service. The pinned Hermes route and its isolation gate are unchanged; ACP providers remain unavailable to workflows/arena/compare/crew. This is a partial Cloudroom capability, not full parity.

## Phase 125 — cumulative ACP protocol-time allowance

With `REDDINGTON_HARNESS_THREAD_SECONDS` set to a whole number from 10 to 604800, a chat thread can reserve no more than that many ACP protocol seconds in total. Unset by default. Every known ACP admission from this phase records the full granted allowance even when the cap is unset, so enabling or lowering it later uses that accumulated count. Previous phases have no historical reservations. The grant is the lower of the configured harness turn duration and remaining allowance; less than ten seconds remaining refuses admission before any user message, receipt or queue transfer is committed. A remaining ten seconds grants a ten-second timeout instead of the larger configured one. The original definition's program, arguments, Git seed, model classification and location do not change. The grant is carried on the in-memory turn reservation only after the database write and is used by the existing protocol deadline/CPU-time path; no default fallback can launch a known ACP turn without a valid grant.

The count is conservative: it reserves the entire grant, never refunds unused time, and remains charged across cancellation, failed launches and server crashes. It bounds the sum of authorized protocol deadlines, not measured wall-clock time including Git preparation, scheduler delays, cancellation grace and process cleanup; it is not cgroup isolation, a billable cost or model-token counter. Queue entries compete for the remaining allowance at admission, and a rejected draft is not converted into a user message. The Studio shows the current count, cap and next grant in the chat and disables new sends when exhausted, while Stop stays available. Thread deletion removes the count; another independent thread has its own allowance, so this is not an instance-wide quota. No real harness service was contacted. Hermes's pinned route and isolation gate remain unchanged.

SQLite user_version 72; no workflow schema or new dependency. The Rust test checks atomic rollback, separate threads and persistent bounds. The real Studio/fake ACP smoke restarts after consuming the first grant, proves the next actual protocol deadline is shortened and a subsequent send is refused, and verifies that two waiting prompts cannot both consume the final grant.

## Phase 126 — isolate and report run-time watchdog failures

The existing one-second run-time watchdog used to abort an entire pass when reading a single revision or settling a single overdue run failed. It also discarded the resulting error at the caller. The sweep now evaluates each open run independently, keeps checking the others when one revision cannot be read, and attempts the remaining overdue settlements even if one fails. A run is counted as stopped only after the same existing terminal transaction commits; an ancillary refresh error cannot undo a committed stop.

The latest completed sweep's failed-check count appears in `protection.run_time_watch_unresolved` and degrades `/api/system/health` while nonzero. `protection.counters.run_time_watch_failures` is cumulative for the process; a successful subsequent sweep clears the current health issue but not this counter. A total sweep error contributes one incomplete check rather than pretending all runs were evaluated. The process logs a bounded, generic diagnostic on first failure, every 60 consecutive failures and recovery, without revision contents, run identifiers or raw errors. These are process-local watchdog diagnostics, not proof that an external worker's own watchdog is healthy or that an unresponsive watchdog can be detected. The existing deadline, terminal failure code and cancellation logic are unchanged.

A Rust test and real Studio smoke deliberately corrupt a revision in a disposable test database, show that another overdue run is still settled, and restore the document to demonstrate recovery of the degraded health state. This addresses a confirmed failure-isolation weakness; it does not claim to explain or fix the intermittent older Phase 103 separate-worker timing failure. No workflow or SQLite schema change, no dependency.

## Files held for a run (Phases 155 and 156)

A webhook call's files and a kept HTTP response are stored before the run or step that will hold them is settled. Review of both changes found four ways for that to go wrong; each is closed in `src/file_receipts.rs`, `src/webhook_files.rs`, `src/workflow_http.rs` and `src/studio_triggers_api.rs`.

| Risk | Before | Now |
| --- | --- | --- |
| A file lands in the `default` workspace when the workflow's cannot be read | `unwrap_or_else(DEFAULT_WORKSPACE)` on storing and on reading a form's file | The error is returned; nothing is stored or read elsewhere |
| A JSON body names a file of the vault | Only form fields named `file_id`/`attachments` were dropped | Dropped from every body a webhook that takes files reads |
| The webhook changes between sign-in and storing | The registration was read again by path and used as found | The registration, its options, secret variable and the workflow's workspace are compared with what the caller was checked against, in the call that stores; a difference answers `409 changed` |
| A file is left with nothing that names it | Possible after a stop, a caller that hung up, a failed delete, a cancelled run or a lost lease | A receipt is written with the file and let go by the call that hands the file over; recovery settles what waited ten minutes |
| Many large bodies at once | Unbounded | `REDDINGTON_WEBHOOK_FILES_AT_ONCE` (1–64, default 4); one more is answered `429`, unread |

`GET /api/system/health` → `protection.held_files` shows `waiting_for_a_run` (receipts) and `webhook_calls_in_memory`.

### An email that may have been delivered (Phase 158)

Review of the `email` channel found that a connection lost after the message's text was written was reported as an ordinary failure, so a node with retries, or a step leased again after a stop, sent the message a second time although the mail server may have taken the first.

| Risk | Before | Now |
| --- | --- | --- |
| Answer lost after the text was written | `rejected`, retried by the node | `delivery_unknown`: the step stops (`Failure::Stopped`), no retry sends |
| The helper does not answer in time, or ends without an answer | `timeout`, retried | Not known: the same |
| The server stops with a message on its way | The step is leased again and sends | The receipt says `started`; the step stops and names the earlier `Message-ID` |
| The server took the message and the step was not finished | Sent again | The receipt says `sent`; the step is finished without sending |
| A cancelled run's attempt never says how it ended | Nothing recorded | The janitor marks the receipt `unknown` |
| A notification filed in `default` when the workflow's workspace cannot be read | `unwrap_or_else(DEFAULT_WORKSPACE)` in `execute_notify_claim` and `fail_notify_claim` | `workspace_for_workflow(..)?` there and before the receipt is written: nothing is sent and nothing is filed |

The receipt (`src/notify_receipts.rs`) is written in the transaction that checks the step's lease, before the helper starts. The verdict is written without a lease, by the attempt the receipt is of only. `protection.email_deliveries` in the health report counts `in_flight` and `unconfirmed`.

Checked by Rust tests (a step that starts again, a refusal then a success, a lease that passed, a workspace that cannot be read, an attempt nobody runs, the id of a message) and by `tests/studio_phase158_email_uncertain_smoke.py` through the real server: a relay that takes the message and loses the answer on a node with three retries (one message), a refusal after the text (retried, same id), "later" twice then taken, a run cancelled and a server killed while the relay holds its answer, and a workflow whose row is removed while its run waits (no message, no notification in any workspace, for `email` and `in_app`).

Left open: nothing asks the mail server afterwards, and there is no action to mark an uncertain delivery as settled; the other channels still post again when an answer is lost.

Checked by Rust tests (workspace that cannot be read, workflow in another workspace, lease lost or run cancelled, step that cannot be finished after the file was stored, recovery before and after the grace time, a file its run did take) and by `tests/studio_phase156_held_files_smoke.py` against a real server (a body sent in two halves with the webhook changed in between, three calls against a limit of two, a response held back while the workflow is moved or the run cancelled, and the rows a stopped server leaves, settled at the next start). No measurement of memory or throughput was made for this change; none is claimed.

Left open: bytes written before their row (see `docs/RELEASE_READINESS.md`), a second process writing between the check and the queueing, and the other nodes' fallback to the `default` workspace (closed in Phase 159: `SqliteStore::workspace_for_workflow` is the one lookup, and it returns the error for a saved workflow whose row cannot be read; `tests/studio_phase159_workspace_or_none_smoke.py`).

### Phase 202: HTTP dispatch receipts before retries and recovery

In a loopback fixture, a POST lost its response after an observable change. The old runtime automatically retried it. A paginated POST that lost the reply to page two sent pages 1 and 2 twice. Both runs reported success. An HTTP node now persists the method and page position under its worker lease before sending a mutation. An unknown result stops the workflow before dispatching again or taking a configured error branch. A retry of an incomplete sequence also stops when replay would resend a previous page. GET preserves ordinary retries.

The shared SQLite receipt uses the existing MCP lease, settlement, and interruption rules. It checks the workspace captured before preparing the request, including on each page. Known local failures before starting the transport can be retried if earlier pages were never sent. A lease replacement requires reconciliation of already acknowledged pages before any new dispatch. A response file still uses the existing lease-checked File Vault settlement. The fixture checks the four mutating methods, a lost response on page two, a real worker interruption, a GET retry, and an acknowledged response kept as a file. It uses only temporary databases and a local peer.

### Phase 201: MCP dispatch receipts for agent and workflow nodes

The native Agent and MCP Tool nodes record each `tools/call` dispatch under its current worker lease before contacting an MCP connector. A worker that lost its lease cannot open a receipt. Recovery in the same run and node treats an earlier authorized dispatch as an effect requiring reconciliation. A lost or unconfirmed connector response leaves an indeterminate result. On recovery, the Agent checks receipts before its first model call. When the live call times out or the response is lost, it stops before another model turn, final answer, or write. The SQLite success and failure paths also stop the workflow before publishing output or taking an error branch. Authorization refusals are handled before the receipt is created, by the existing tool policy. An acknowledgment describes the connector response. It cannot establish whether arbitrary external work was completed.

The durable record includes an attempt-scoped operation ID and its run, workspace, workflow revision, node, agent, connector and tool references, lease epoch, position and timestamps. The references use bounded catalog identifiers or a SHA-256 fingerprint of the identifier. Receipts exclude endpoints, arguments, results and credentials. The operation ID appears in the stopped step for the operator to reconcile. A manually started run has its own identity. Both Canvas and linked Chat use this receipt when running the saved workflow. `tools/list` remains on its existing read-only path. The approval-based MCP path keeps its separate grant and receipt.

#### Recovery and timeout regression

The real-server smoke forces a process interruption or waits through an actual MCP timeout after the loopback counter changes. In each case the synthetic model would report success or call an authorized file write in a temporary workspace. On the earlier candidate all four workflows succeeded and both write variants created a file. The final guard must dead-letter all four runs with the operation ID and one dispatch, issue no additional model request, and leave the temporary workspace untouched. The SQLite tests also cover concurrent receipt admission, stale leases, direct settlement and upgrading earlier receipts.

A separate scenario pauses the original worker while two separate processes share the queue, expires the lease and lets the second worker take over. The late response is retained as an acknowledgment. The original worker checks its lease before continuing, so it cannot send another model turn or take the proposed write. After an MCP call, another effect in that agent loop also requires a current lease at its admission check.

#### Synthetic recovery measurement

This benchmark compares the consolidation before Phase 201 with its initial receipt pilot, before the follow-up guard from review. Debug builds in the same Cloud workspace. Twenty sequential fresh databases per binary for the Agent node, using a loopback model and MCP counter. The worker is killed after the counter increments but before the result returns. The test advances the stored lease deadline to remove lease duration from the measurement. Recovery time measures restart through local terminal settlement. It excludes the real wait for lease expiry.

| Metric | Consolidation before the pilot | Durable receipt pilot |
| --- | ---: | ---: |
| Scenarios settled | 20/20 | 20/20 |
| Scenarios with an extra effect dispatch | 20/20 | 0/20 |
| Scenarios stopped for operator reconciliation | 0/20 | 20/20 |
| Model requests | 60 | 40 |
| Model message UTF-8 bytes in / out | 34,480 / 6,160 | 16,640 / 6,000 |
| Recovery mean / p95 / p99, ms | 305.8 / 357.2 / 361.3 | 135.0 / 157.8 / 160.6 |
| Child process CPU total, s | 11.638 | 20.322 |
| Child process peak RSS, KiB | 67,944 | 67,944 |
| Sequential scenarios/s | 0.884 | 1.048 |

The simulated model did not report token usage. The corrected result settles for operator action earlier in the scenario, so lower wall latency does not establish that ordinary successful dispatch is faster. CPU was higher in this sample. The smoke and benchmark are `tests/studio_phase201_mcp_effect_receipt_smoke.py` and `tests/studio_phase201_mcp_effect_bench.py`. Run the benchmark with `REDDINGTON_TEST_BIN` set to the corresponding debug artifact and add `--baseline` when using the pre-pilot binary.
