# Release readiness

State of `consolidate/v0.1-editor` ahead of a first release. Nothing here is a
release: the crate is still `0.1.0`, there is no tag, and `main` is untouched.
Cutting a release, choosing its version and tagging it are the owner's decisions.

## Workflow diagnosis and durable observation

Phase 260 scopes the new Studio diagnostic, run observations, and actions to the selected workspace and the retained admission scope. The existing roles apply at the instance level. A viewer can read diagnostic metadata, an editor can cancel and resume an eligible waiting step, and an owner can submit replay. The diagnostic is a snapshot. The write rechecks authority, workspace and state.

Closing the browser can leave a workflow Chat run active when its fixed revision is certified local and free of effectful nodes, callbacks and error workflows. The Chat handler keeps its deadline while the server stays up. After restart the persisted workflow limits govern execution. An open workflow run prevents removing or relinking its Chat origin. The thread can recover the run reference after restart and inspect the saved state. Persisted run events resume by sequence, with an explicit gap if the supplied cursor is unavailable. Model text deltas and an interrupted assistant message are outside the durable event contract.

Replay holds the intent and admission in one SQLite transaction. Its deduplication scope is workspace, owner and intent key. It uses the retained source input and revision, and refuses pending, uncertain or acknowledged effects. No replay guarantee is offered for arbitrary external integrations. The existing DLQ path is separate.

## Message actions while a reply is open

Phase 258 redraws the active message list when streaming starts. The browser guards Undo and Edit while the same thread is streaming. The server still checks whether the thread has a reply pending and whether the requested message can be changed. The Chromium regression holds the real request open and verifies that actions return on the saved transcript.

## Server resources and diagnostic downloads

Phase 257 samples the Rust server process on Linux. Queue workers in that same process contribute to CPU and RAM. Supervisors, separate worker processes and child processes have their own resource usage. The dashboard shows CPU as a percentage of one core between samples and can exceed 100% when the server uses multiple threads. Outside Linux or if a reading fails, the affected measurement is unavailable. The collector uses OS counters without starting a polling service.

The owner-only diagnostic export contains versioned measurements and aggregate counts. It omits environment names and values, worker identities, request contents and filesystem paths. It uses the current snapshot and a fixed download name, without storing reports or creating another work queue.

## Bounded JMESPath expressions

Phase 256 uses JMESPath 0.5.0 for field and index selection, bounded projections, compact multiselects and equality filters with a string, boolean or null literal. Put `jmespath` first in a token’s filter chain to query the original selected JSON value. They can return integers without coercion. Functions, flattening, slicing, compound literals and numeric comparisons are outside this subset. A template argument is a literal surrounded by single or double quotes. As with existing template functions, the chosen delimiter cannot occur within the argument.

Each query is limited to 256 UTF-8 bytes, its JSON input and result to 16 KiB, and its input to 64 members per collection and 512 values. An AST budget bounds projected work. The evaluator rejects sensitive names and recognizable credential material before evaluating. The template retains an unresolved token if the query fails. This implementation covers the data-query portion of N05. JavaScript and Luxon require separate runtime and limit qualification. [Dependency review](../audit/licensing/jmespath-dependencies.md)

## Workspace security reports

Phase 255 inspects saved configuration within one workspace snapshot and records a versioned report in the existing audit history. The checks cover ingress configuration, credential references, selected HTTP actions, native table changes and File Vault ingestion. The report lists its coverage and any controls outside the inspection. A review finding calls for examining a configuration choice. The inspection starts no workflows and records no credential values, paths or instruction text. Audit retention determines how long earlier reports are available. [Audited n8n documentation](https://github.com/n8n-io/n8n-docs/blob/10be55e99d76e03522f83ffc954157ffccc6e935/docs/deploy/host-n8n/configure-n8n/security/run-security-audits.md)

## Search in explicitly shared workflow conversations

Phase 254 binds a thread's sharing grant to a saved reader revision in the same workspace. Only a saved Agent node that explicitly enables the separate shared-message tool can use it. Both primary and fallback model routes must be on loopback. Search checks the active grant, workspace, certified origins and expiry in SQLite before returning bounded excerpts. Its arguments control the search text and result count. A reader revision can use returned excerpts in its outputs. Revocation applies to future reads. Direct-model and harness conversation sharing and wider history navigation have separate scope and validation requirements.

## Conversation export boundary

Phase 253 reconciles the preserved 226-R export boundary at `3006f0381c4314ce42939c9476fc248f5867e358`. The exporter reads the thread, messages and known sensitive workspace variables in one SQLite snapshot. The three formats check their own output. JSONL emits a single session record with the same fields as JSON. Markdown includes the title, purpose, messages and trace labels. The browser requests the active workspace explicitly. Bulk archives, session import and the reference product's HTML, QMD and trace formats still need qualification. [Audited Hermes export formats](https://github.com/NousResearch/hermes-agent/blob/ce8adb94fa40ae36516894217f7359e12476a193/apps/docs/content/en/user-guide/sessions.mdx#exporting-sessions)

## Chat thread purpose

New threads derive a title and a purpose line from the first accepted message. The purpose is literal single-line text up to 280 UTF-8 bytes. Automatic derivation makes no model request and skips credential-shaped input. A manually edited or cleared purpose takes precedence. Undo removes a generated purpose when it removes the source message. Existing messages are not rewritten. The existing explicit local model suggestion checks that the title revision still matches before committing its reply.

## Canvas group descriptions and collapse

Group descriptions are plain text up to 280 UTF-8 bytes. Existing workflows load with empty descriptions and expanded groups. A collapsed group uses the saved frame bounds to find its members. In overlapping collapsed frames, the first frame in the workflow owns the projection. The header retains connections to nodes outside the group. Expand the frame before inserting a node on a connection that touches a hidden member. The layout metadata has no effect on the execution graph.

## Bulk history replay

Phase 250 adds bounded sequential template loops to the local workflow allowlist. Parallel loops, code and model loops, and any new combination with a callback Wait remain excluded. The replay checks the full saved graph and uses the original input and revision. The same SQLite transaction checks the source's effect receipts and legacy effect records, admits the new run, and records the result for that target. Pending, uncertain or previously confirmed effects block replay. A receipt for a request that never left the worker does not block an otherwise eligible graph. The existing single-run and dead-letter actions have their own policies.

## Scoped workflow Chat message search

Both workflow Chat admission paths record the server-persisted user prompt and the conversation in the run transaction. A workflow must enable the read-only tool explicitly. It checks the current linked workflow, workspace, retention, and the earlier message's certified origin. A search reads at most 100 earlier messages and returns up to five excerpts of at most 320 UTF-8 bytes. Excerpts are untrusted data.

Cross-workflow search, direct-model and harness conversation search, and old messages without the admission record are outside this increment. Runs started from the Canvas, API or a replay cannot acquire a chat origin from their input. The existing title search remains available.

## Partial execution through named join inputs

The partial-run planner supports scalar joins with 2 to 8 declared and connected inputs. A saved route may skip one or more named inputs if at least one input remains active. It retains the declared order for a first-produced join. A changed route, source or input order requires a fresh evaluation. A step that becomes eligible after a route change must also pass the existing replay restrictions. Item batches and reuse of prior approvals or effects remain excluded.

## Form deadlines and local callback acknowledgements

The in-run Human Input deadline starts when the step opens and ranges from 1 millisecond to 24 hours. The database decides expiry and response under the same transaction rules. An expired approval cancels the run. A form that does not require a decision may explicitly continue on expiry and emits `decision = "timeout"` with empty values. Late answers receive a conflict. A timed-out form is distinct from the answers on a published form page.

The operator can set a fixed JSON object of up to 4 KiB for a local one-time webhook grant and choose status 200 or 202. The default remains HTTP 204. The acknowledgement commits with consumption and the resumed wait. Grant creation and callback consumption check the current time after acquiring the SQLite write transaction. The callback credential and loopback restriction still apply. Custom headers, downstream response modes, remote ingress and visitor continuation of a parked form remain outside the increment.

## Published form pages

An opted-in Form publication can use 2 to 8 pages and up to 32 fields. It accepts strings, choices, booleans, numbers and integers within the browser's safe integer range. Supported string formats are date, e-mail and time of day. A published page supplies no time zone. The server checks new submissions against the form schema before admission. Submitting the same answers again in the tab can recover the existing receipt. Editing the answers or reloading the form allows a new submission. Refresh also clears the in-progress answers. Classic form and Chat schemas retain their existing contracts. File and password inputs, reloading an in-progress page and allowing a published visitor to answer a running Human Input node remain outside this increment. Publication authorization and the tested-revision gate still apply.

## Saved filters and history maintenance

Each editor can save up to 32 filters per workspace. History operations require the owner and freeze up to 1,000 matching run IDs. The owner confirms the snapshot in Studio. Starting an action and advancing its chunks have persistent receipts. At most 12 rows are handled per request. Replay applies to failed runs of supported local workflows and observes the workspace run budget. The global open-run limit pauses further admissions. Replay of workflows with other node classes stays available through their existing individual paths and approvals. Removal clears retained execution payloads and annotations and hides the row in the history list. Operational evidence, including external receipts and the removal event, remains available. Active runs and runs with unresolved effects cannot be removed. Independent records, such as chat messages that mention an execution, follow their own retention.

## Absolute and bounded signal waits

Wait version 3 supports absolute UTC timestamps and optional relative or absolute signal deadlines in workflow schema 32. Versions 1 and 2 preserve their saved semantics. Both bounded and unbounded signal waits use the same local webhook authorization. A grant expires at the earlier of its requested lifetime and the signal deadline. At or after that instant, a callback cannot resume the run. A timeout marks the step's output with its deadline outcome. An output that exceeds the durable payload limit after adding the marker fails visibly. The timer and outcome are persisted, and the waiting step holds no active worker lease. Absolute wait times must be supplied explicitly in UTC. Form deadlines remain a separate capability.

## Compatible partial workflow runs

Only retained, successful original manual runs with recorded workspace provenance can supply inputs. Older runs still open normally. The new action compares saved revisions, graph bindings and exact input. It restores scalar Manual, Manual Trigger and literal Set outputs, plus Condition and Switch outputs with a compatible recorded branch and a single input in the graph runtime. A restored trigger keeps its original event metadata. The selected node uses normal permissions. A path excluded by a restored branch prevents admission. A changed routing rule runs again and can skip the requested step. An unsupported prerequisite, protected values or missing retained input prevent admission. Item batches, dynamic upstream steps, multi-input nodes and workflows with custom execution ceilings are outside the reuse mode. Ordinary replay of a run that used saved inputs is disabled. The separate **Execute step** action continues to execute the current prerequisites normally.

## Workflow drafts and trigger publication

Drafts use an optimistic generation check per workspace, editor and workflow. The editor keeps up to 32 drafts per scope, and each document is limited to 256 KiB. A draft with a stale base remains available for manual discard. Saving a draft cannot enqueue a run or change trigger routing. The explicit trigger publication API uses an existing saved revision. The live queue rechecks that publication and its workspace within admission. Unpublishing does not cancel previously admitted runs. Older trigger registrations use their existing behavior until explicitly published. Operator-managed published apps and local workflow webhooks keep their separate publication policies.

## One-time Wait webhooks

The grant endpoint requires an authenticated operator and `REDDINGTON_WORKFLOW_WEBHOOKS=local`. The delivery route requires a loopback peer and local host. Each waiting step can hold one active grant and at most eight grants over its lifetime. The caller sends a Bearer credential only in the Authorization header. Backup copies omit grants. Cancellation, workspace transfer, expiry and consumption invalidate admission. The response is an empty HTTP 204 receipt. Custom status, headers, workflow response modes and remote ingress remain outside this phase. The reference includes form deadlines and additional webhook method, authentication and response choices. [Reference Wait documentation](https://github.com/n8n-io/n8n-docs/blob/10be55e99d76e03522f83ffc954157ffccc6e935/docs/integrations/builtin/core-nodes/n8n-nodes-base.wait.md)

## Calendar cron fields

Explicit years range from 1970 to 2199. Calendar operators occupy a whole field, and one of the two day fields may use `?`. A bounded schedule has no next run after its final slot, including a slot delayed within its jitter window. The native schedule editor and routines support these forms. Source-specific schedule import remains a separate compatibility surface.

## Execution metadata and time estimates

An editor can record up to 12 short scalar text fields for a run. Metadata rejects JSON objects and arrays, including ones encoded as text. Exact history filters use the existing workspace scope. The manual duration estimate belongs to that execution. Savings use wall-clock time and only appear for a successful run with a valid completion timestamp. The workflow's saved settings capture allowed scalar outputs from completed nodes when the run ends. Annotations stay with the history record when payload retention clears inputs and outputs. Deleting the run removes its annotations.

## SQL list queries

SQL Merge runs a read-only query against two input lists in a private in-memory database. It supports selected deterministic functions and limits statements, columns, query operations, list sizes and result bytes. It uses SQLite scalar types and JSON text for structured values. Queries cannot access workflow storage, other workspaces or external databases.

## Schedule durability

Schedule edits read the deadline under SQLite's write reservation. A routine reserves its due slot before dispatch, and an equivalent edit preserves the consumed state across restart. There is still a failure window between reserving a slot and recording a run in the queue.

## Input mapping scope

The inspector previews a saved workflow's latest run input and available upstream outputs. Its JSON view lists field previews, with up to 160 characters per value. The catalog limits nesting, list indices and entries per source. Protected previews stay masked. Workflow execution reads the values from the current run. Arbitrary JavaScript, Luxon and JMESPath remain outside the expression runtime.

## What is checked on every pull request

`.github/workflows/phase-0.yml` runs, in order:

| Check | Command |
| --- | --- |
| Contract and unit tests (Python) | `python3 -m unittest discover -s tests -v` |
| Studio JavaScript syntax | `node --input-type=module --check` on every `web/*.js` |
| Rust format, tests, lints | `cargo fmt --all --check`, `cargo test --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings` |
| API smokes, one per phase | `python3 tests/studio_phase*_smoke.py` and the earlier process smokes |
| Browser audit | `python3 tests/studio_release_e2e.py` |

### Tests in the repository that nothing runs

Twenty-four older browser smokes (`tests/browser_smoke.py`, `tests/studio_workflow_*_smoke.py`,
`tests/studio_profile_*_smoke.py`, `tests/studio_memory_*_smoke.py` and others) import
Playwright for Python, which CI does not install; they were written for the interface
before the redesign and have not been run since. `tests/acp_isolation_smoke.py` needs
Bubblewrap with user namespaces and `tests/mcp_sdk_smoke.py` needs a prepared runtime.
Treat what they cover as unverified, apart from what the browser audit below repeats.

## Browser audit

`tests/studio_release_e2e.py` starts three local instances and a stand-in model
endpoint, then drives Chromium through `tests/e2e/release_audit.cjs`:

1. The shell: one-line header (`Editor | Executions | Chat | Split | Arena`), Save, Execute workflow, Copy CLI inside the `•••` menu.
2. Canvas: open a workflow, execute it, the run succeeds.
3. Chat: a direct-model thread streams a reply.
4. Arena: two candidates answer side by side.
5. Packages and integrations: a workflow is picked from the checklist and exported; every hub section renders; a package from another instance is inspected, mapped to a local provider and imported.
6. Audit: the log lists what happened.
7. Sign-in on: a viewer cannot save; an owner sees the members, reloads them, changes a role and removes a member; a wrong token is refused.
8. Node editor: a double-click on a node opens the three panes (INPUT, Parameters, OUTPUT) and Back returns to the canvas.
9. Node drawer: the `+` on a node opens "What happens next?", a search finds a node kind, the new node is added and connected, a node can be dragged, and the hover action deletes it. These use real mouse clicks.
10. Command palette: Ctrl+K finds Copy CLI.
11. Executions: the header view lists the run that just finished.
12. Explorer: every tab of every rail panel renders without a page error or a failed request, and each drawer a tab opens can be closed.
13. Phone: at 390 px wide the page does not scroll sideways and Save and Execute workflow are on screen.
14. Editor, on two workflows of their own: the hover Delete of a node removes that node and not the selected one; leaving unsaved edits asks first and answering no keeps them.
15. Run input and workflow JSON: the dialog is reached from the `•••` menu, the typed input is what the run is sent, an export is shown and a pasted bundle is imported.
16. Node editor: the `•••` menu opens above it, a field pill goes in at the caret, Back to canvas keeps what was typed, an invalid field keeps the editor open with the reason in sight.
17. A memory node bound to a path can be left and is saved with its path; a node put on a connection of a new workflow saves.

The audit fails on any page error or unexpected 4xx/5xx response. To run it locally:

```
cargo build --locked
npm install --no-save playwright@1.63.0 && npx playwright install chromium
python3 tests/studio_release_e2e.py
```

It does not cover: each node kind's parameters field by field, creating
triggers and schedules, uploading to the file vault, editing knowledge and data
tables, or sending through channel gateways. Those have API smokes only. The
phone check covers the first screen only.

### Rough edges the audit found in the layout

These are left for the visual design work; nothing here loses data.

- The side drawer (Workflows, Explorer) is drawn over the page. In the Chat and
  Split views it covers the thread list, **+ New Thread** and **Send Thread**
  until it is closed with its rail icon.
- Drawers opened from Explorer tabs (Tables, Tests, Prompts, Evals, Variables,
  Cache, Analytics) stay open when the view or the rail panel changes, and can
  cover **Execute workflow** or each other's Close button.
- The header shows the workspace label over the start of the workflow name when
  the name is long.

### Features that answer without doing the work

Found by the review. The first group is fixed (Phase 66): agent, compare and crew
steps no longer invent a reply when their model fails, and the two outputs that
are not the result of a call carry `simulated: true`. Phase 111 also stops a tool loop without a final model answer instead of reporting successful canned prose. Still open:

- **Published OpenAI-compatible endpoint** (fixed in Phase 68 for the answer,
  `usage` and `stream: true`): since Phase 102 a workflow that ends in one
  model node streams its answer as it is written; every other workflow still
  carries the final answer in one chunk. See the limits of Phase 102 below.
- **MCP presets** for Slack and Postgres were made startable in Phase 70, against
  a stand-in server: the reference servers themselves were not run.
- **MCP v2 preview (H-P1 reviewed in Phase 87)**: intentionally limited to the authenticated, pinned pure fixture by ADR 0006; general MCP calls use `mcp_tool`. Do not broaden the legacy approval gate or claim arbitrary MCP dispatch through it.
- **Routine memory summaries (A-P5 fixed in Phase 87)**: read/search and actual successful mutation receipts are distinguished; arbitrary output and simulated or restored steps do not prove an update. Failed steps may have uncertain effects and this summary is not an exhaustive audit of agent tools.
- **Checkpoints**: Phase 86 adds a real local continuation for a succeeded, explicitly stopped linear workflow checkpoint, without repeating its prefix. Teleport and handoff prepare metadata; provider/harness migration, complex frontiers, portable restoration and cumulative budgets are not implemented.
- **GPU rental, create call with no clear answer (Phase 95)**: `unconfirmed` blocks rent/edit/delete and retains an approved reserve or greater elapsed estimate. Owner console attestation is `reconciled`, not provider-confirmed `destroyed`. Historical failed rows are not reclassified; real invoices remain outside the application.
- **Agent panel model `deterministic-local`** records the turn and answers
  "Recorded locally: …" by design; it is named as such in the model list.
  Registered providers cannot be chosen there (the chat threads can).
- **System health** (fixed in Phase 72 for workers): it is degraded, with the
  reason, when steps wait and no worker is alive, and counts the providers
  that could be called. It still does not call a model provider to see whether
  it answers.
- **Media node (Phase 88)**: `vision_payload` now requires a MIME-matching recognized raster header, while `extract_text` can still report metadata for an unrecognized file. Header-only validation is not decoding or inference. Model preparation omits unrecognized images with a notice. Since Phase 73 `parse_table` keeps rows rather than text when a file does not fit; the Docker image installs `pdftotext` since Phase 70.

- **Web research templates (D-P3 fixed in Phase 90)**: new instances of both research templates use the supplied URL and configured model instead of fixed HTML and a pinned reply. The smoke uses local HTTP and model stand-ins; in-app notifications remain explicitly dry-run previews. Existing saved instances are not rewritten.

- **Credential checks (D-P4 clarified in Phase 91)**: the configuration check does not contact the vendor; the API and UI say so explicitly. A blocked URL is distinguished from a configured environment. Actual authentication against vendor endpoints remains unverified and requires authorized integration calls.

- **Destructive node tests (D-P5 fixed for cache, tables and inline media in Phases 92–93)**: cache and data table previews execute and roll back SQL changes by default; intentional live calls require `apply: true`. Inline media tests extract and redact without storing a file or ingesting knowledge. Other external node test effects are outside this change.

### Found by the review of the interface and not fixed

- **Panels the node editor hides.** The redesign hides every panel of the older
  layout that sat in the inspector, and nothing else shows these yet: profile
  goals, kanban and routines, the local agent panel with profile memory, skill
  administration (saved revisions), the effect panel, the MCP catalog and the MCP
  preview. Their APIs work and have smokes; in the Studio they cannot be reached.
  Where they should live is a design decision.
- **Chat while a reply streams.** A refresh of the thread list redraws the open
  thread, which detaches the reply being written and a pending permission card;
  a send that fails loses the typed text; searching threads can change which
  conversation is open.
- **Published app page with sign-in on.** Its file upload calls a route that
  needs a session, so it fails; with sign-in off the file goes to the default
  workspace.
- **Explorer lists** for credential profiles, published apps, knowledge and
  variables are not redrawn after a create or delete until the tab is reopened.
- **Human input.** Pending forms are rebuilt on every run event, which can
  reset a form somebody is filling in.

### Recorded in Phase 71 and not fixed
- A dead-letter replay that outlasts its request is watched until its run ends,
  but not across a server restart: the entry then stays open.
- The public page of a published app uploads attachments to a protected
  endpoint: with sign-in on, the upload fails; without it, the file lands in
  the Default workspace. A public upload endpoint with a quota is a design
  decision.
- A stdio MCP server outlives its helper when the helper is killed outright.

### Limits of converted n8n AI nodes (Phase 84)
- An AI Agent becomes an `llm` node, which calls the model once and calls no
  tools: the tools n8n connected are named in the report and have to be put
  on an `agent` node's profile by hand.
- Chat memory, output parsers, retrievers, vector stores and embeddings are
  not carried over. Only the AI Agent, the Basic LLM Chain and OpenAI's
  "message a model" node are converted.
- A provider is picked only by an exact match of the model id; `llama-local`
  as a stand-in will not answer unless a local model server is running.
- Model options (temperature, maximum tokens, JSON output) are not carried.
- The system message is the start of the prompt, not a separate system role.
- Other fields that read `chatInput` after a chat trigger are not rewritten
  to `prompt`.
- Parameter names were checked against n8n's node descriptions at the commit
  named in the parity matrix and against exports written by hand, not
  against a running n8n. Checked in a headless browser by hand (8 of 8
  checks); no browser test for it runs in CI.

### Limits of the run keep time (Phase 100)
- It is off by default: with nothing set, runs keep their input and outputs
  for ever, as before.
- It goes by age only. There is no "keep the newest N runs", no keep time
  per workflow and none per outcome.
- The rows of runs, steps and events are never removed, so those tables keep
  growing; only their content is.
- Dead-letter entries, trigger history, notifications and chat messages keep
  their own copies under their own keep times. With only the run keep time
  set, a payload can outlive its run there.
- Session checkpoints and File Vault files are not covered. A checkpoint
  saved by a `checkpoint` node keeps a copy of the context it saved after
  the run's data is gone (seen in a probe), and continuing from it is then
  refused.
- A run left alone when its turn came is picked up up to 120 janitor passes
  later (an hour at the default interval).
- Removed content is overwritten in the live database files; nothing is
  claimed about backups or copies made before.
- The cost of a pass was measured with SQLite on the development container
  (200,000 ended runs), not through a running server under load.
- How the Studio shows such a run was checked in a headless browser by hand
  (10 of 10 checks); no browser test for it runs in CI.

### Limits of Import cURL (Phase 101)
- A key inside the path of an address (as some webhook and bot addresses
  have) cannot be told from an identifier: it is imported with the address
  and a note says so.
- Which names count as a credential is a list of patterns. A harmless field
  that matches (for example `session_count`) is left out and named; a key
  under an unusual name with an unremarkable value is not recognised.
- Not imported: multipart forms, files, HEAD and OPTIONS, more than one
  request, commands in Windows `cmd` quoting (`^"`), options the reader does
  not know. A key in the query has no Credential Profile kind to move to.
- Repeated headers keep the last value; a query with a repeated field stays
  in the address.
- The command travels to the server once in the request body. It is not
  stored or logged there, but a reverse proxy in front of the server that
  logs bodies would see it.
- The page part was checked in a headless browser by hand (15 of 15
  checks); no browser test for it runs in CI.

### Limits of the live answer stream (Phase 102)
- Only a workflow that ends in one `llm` node streams as it is written. An
  `agent`, `crew`, `router` or `compare` node at the end, a node after the
  model node, an output schema, a condition, a switch or an error branch all
  mean one frame at the end.
- Text is held back to the last whole word, so the last word of each piece
  arrives one piece late; an answer with no whitespace arrives at the end.
- Past 256 KiB of live text the rest of an answer arrives at the end.
- A second attempt of the model node that says something else ends the
  stream with `answer_changed`; the run's answer is then read from the run.
- Tried against a local stand-in model that streams with pauses, with workers
  inside the server and with a separate worker process. No OpenAI client
  library and no real provider was used.
- `/api/run/{slug}` and the app page `/app/{slug}` do not stream.

### Limits of email from a notify node (Phase 158)
- Checked against mail servers written for the test, over TLS, STARTTLS
  and in the clear. No real mail server or provider was used; sign-in
  methods other than PLAIN and LOGIN, and providers that want OAuth2
  (Gmail and Microsoft 365 for most accounts), were not exercised and
  OAuth2 is not there.
- Plain text only. No HTML, attachments or display names; addresses are
  ASCII. (Cc, Bcc and Reply-To: since Phase 171.)
- "Delivered" means the mail server took the message. Bounces, spam
  filtering and whether the sender's domain is allowed to send from that
  server (SPF, DKIM) are outside what the step sees.
- The addresses a message went to are kept in the run, in the step's
  output and in the notifications, in the clear. Where `email_to` comes
  from a run's input, anyone who can start that run can make the server
  send its text to up to ten addresses of their choosing.
- A reason for a step that failed before anything was sent (variable not
  set, an address that is not one) is not on the run; it is in the
  editor's test and the health check. That is so on the other channels
  too.
- An uncertain delivery is not resolved by the program. Nothing asks the
  mail server afterwards whether it took the message (SMTP has no such
  question), and there is no screen or API to mark one as delivered or
  not: a person looks for the `Message-ID` in the mail server's log and,
  if the message did not go, replays the run. The count under
  `protection.email_deliveries.unconfirmed` falls only when the run's
  history is removed.
- The stable `Message-ID` lets a mail server or a reader that removes
  duplicates do so. Whether a given server does was not checked, and
  nothing here relies on it: a second copy is prevented by not sending.
- A message whose text was only partly written when the connection broke
  is also reported as "may have been delivered", though a server that
  follows the protocol delivers nothing without the final line. The
  program cannot tell how much arrived.
- On the other channels (Slack, Discord, Telegram, webhook) a call whose
  answer is lost is still an ordinary failure, and a node with retries
  posts again.
- The relays of the test take the message and then lose the answer, hold
  it, or refuse; a server stopped by `kill -9` and a cancelled run were
  exercised. A worker in another process (`REDDINGTON_WORKER=external`)
  goes through the same code and was not exercised for this.
- Each message starts a helper process and a new connection; nothing is
  pooled. A step waits up to 20 s a stage of the conversation and 40 s in
  all.
- With `?tls=none` the account, if the URL names one, and the message
  travel in the clear.
- The notifications table is made again once when an older database is
  opened. With very many notifications that first start takes longer; it
  was timed with none.

### Limits of a schedule that fires once (Phase 157)
- The server's own scheduler looks for due triggers once a second: a
  one-shot time fires up to a second after its instant.
- A time already behind is saved without a word from the save; only the
  trigger's line says `no further run`.
- A trigger whose time passed while the server was down fires late. If the
  trigger was deleted and registered anew in between, or paused and resumed,
  it does not.
- On a routine the line is checked when the routine is created and when it
  is run by hand. The routine supervisor firing a one-shot routine at its
  time was not exercised.
- No list of times; a second time is a second trigger or a new line.
  (A time counted from when the line is set, `in:20m`, came with Phase 177.)
- Zone rules come from the system's time zone database, as for cron lines.

### Limits of files on a webhook (Phase 156)
- Checked with forms built by the test, not with a browser form or a real
  service that posts files.
- No anonymous uploads: the option is refused without `secret_env` or
  `allowed_ips`. A public upload form needs something in front of it.
- A call's body is held in memory while it is read and split: up to
  12 MiB a call, about three times over, for
  `REDDINGTON_WEBHOOK_FILES_AT_ONCE` calls at once (default 4) from
  callers who passed the sign-in; one more is answered `429`. The count
  is of calls, not of bytes, and is one for the whole server, not per
  webhook or per caller: one caller with the secret can keep the others
  waiting.
- A caller who is refused (wrong secret, address not listed, trigger
  paused) is answered without their body being read, and the connection
  is closed. A client that sends a large body to the end before it reads
  the answer sees a broken connection, not the 401.
- Files stay in the vault after the run; nothing removes them with it. A
  run that is cancelled or fails keeps its files.
- If the server stops between storing the files and queueing the run, the
  files are deleted ten minutes later, at the next start or janitor pass
  (their receipts say no run took them). Until then they are in the vault.
  Whether a run took a file is read from the run's input naming the file's
  id; a run whose input was removed by a retention setting within those
  ten minutes would not be seen.
- The bytes of a file are written before its row is. A server that stops
  between the two leaves bytes on disk that no row names: nothing can read
  them, and nothing removes them (the folder is shared by every database
  beside it, so the server does not delete what it finds no row for).
- The check that a webhook is unchanged and the storing of the files are
  one call to the store, which one server makes one at a time. A second
  process writing to the same database (the `run` command with another
  workspace, say) between that call and the queueing of the run is not
  excluded.
- "Killed at a chosen instant" is not something a test here does: the
  rows a stop leaves are written into the database with the server down,
  and the recovery is checked at the next start.
- The parser reads `name` and `filename` as written; `filename*` (names
  outside ASCII, RFC 5987) is not read, and such a file is named `upload`
  or by its plain `filename`.
- An SVG or XML body is read as text, not as a file; send it in a form to
  keep it as a file.
- The chat and the channel gateways do not take files this way.

### Limits of a workflow fetched from an address (Phase 165)
- Public addresses without a sign-in only: no header, token or cookie can
  be sent, and a link to a file's page (not its raw content) is refused as
  not a workflow.
- Two steps: fetch, then import. There is no import in one call, no
  `reddington import --url`, and no library of shared workflows.
- No address outside the test machine was called. The file host in the
  smoke is local, reached with the leave an instance needs to call its own
  machine; a refusal of a redirect to a private host is the helper's
  existing behaviour and was not exercised again here.
- 256 KiB, which is what the import takes.
- A fetched n8n export is not converted, only pointed at the converter.
- Whoever may edit workflows may make the server request an address:
  the host policy is what keeps that off the instance's own network.

### Limits of what a node has under its settings (Phase 167)
- A note is plain text: no Markdown, no links. On the canvas only its
  first line is shown, cut at 90 characters; the whole note is the node's
  tooltip and is in its editor.
- The check for a credential in a note is the same pattern check used for
  sticky notes (`sk-…`, `Bearer …`, `Authorization:`, `api_key=`). It is
  not a scanner: a credential in another shape is not noticed.
- Retry waits the same time between every two attempts; there is no
  growing wait for a node with a retry setting, and no retry only for
  some kinds of error.
- Phase 207 adds the item-mode switches and directly mapped error ports where compatible. The converter reports item settings and unresolved error branches for operator review.
- The retry timing was checked against a local stand-in that hangs up
  (two attempts 1.5 s apart; five attempts); the five-second wait itself
  was not waited out in a test.

### Limits of item-mode node settings (Phase 207)

- Execute Once selects one incoming item before any action or batch slice. Always Output Data creates an unpaired empty object on the primary output. Both are explicit options for supported item-mode action nodes. Legacy graphs and previously published revisions keep their saved settings.
- Item errors settle at the step level after retries. Continue and Route error reshape that step's inputs into annotated items. An oversized rejected batch retains bounded failure information. These options do not give external effects permission to retry.
- Errors from placeholder or ambiguous mappings require review. Phase 209 covers bounded, directly mapped Set and Template chains.

### Limits of mapped expression operands (Phase 224)

- Replace, Split and Join accept bounded strings from exact `input.path` references. The existing parser evaluates fixed functions. It leaves expressions requiring JavaScript, Luxon or JMESPath outside this subset.
- The same path check applies to numeric, text and conditional operands. The runtime reads only the current input and rejects sensitive field names before lookup. Integer division refuses out-of-range integer results without coercing them to floating point.
- Reused the text operand, signed division and input path safeguards from the preserved candidate chain, with a new combined validation. [Text operands](https://github.com/gasparcsneto/Reddington/commit/058acedc6ab54eafaea8a4a7973cdc111f47c35f) · [Signed division](https://github.com/gasparcsneto/Reddington/commit/db95a86495e22665926e050e0e97593c1ff98a59) · [Path safeguards](https://github.com/gasparcsneto/Reddington/commit/9192d69cfd057540887a2dec01137249498e7a24)

### Limits of Merge Lists in item mode (Phase 225)

- Both lists belong to the current item. The existing merge modes compare the full key values and preserve the original order of matching rows. They do not join lists across different items.
- Each result array is limited to 10,000 rows and a 64 KiB byte budget during construction. The step also checks the encoded output, including item lineage and other payload fields. The array guard is based on the preserved bounds change. [Preserved candidate](https://github.com/gasparcsneto/Reddington/commit/061d72e590660d8f38e96a62d1f6c318c33c61e1)
- The SQL merge mode and independent wait URL remain open in N15.

### Limits of a wait without a deadline (Phase 226)

- A schema-32 workflow in legacy mode can wait for an editor without a node deadline. The existing editor route handles the resume in the same transaction as the step's completion. Run cancellation and run limits still apply.
- The SQLite migration preserves existing timed waits and supports databases at the current user version. Resuming a timed wait still follows its deadline.
- Canvas uses the existing run inspector. Workflow Chat returns its linked run once it is waiting for a resume. A public one-time resume URL and source response settings still require separate work.

### Limits of a durable wait in item mode (Phase 227)

- The runtime rebuilds input from the pinned revision and the produced predecessor, even after a new revision is published. An editor resume attaches the sanitized body to each output item and commits its receipt and completion together.
- The existing 64 KiB step result limit includes the body repeated across items and their lineage. If it is exceeded, the resume is rejected and the wait can accept a smaller body. Legacy workflows still carry a plain payload.
- The editor-only authorization and existing cancellation rules still apply. An independent resume URL and source response settings remain open.

### Limits of mapped operands and boolean helpers (Phase 228)

- Helpers read supported input paths once per argument. Each receiving helper validates the original JSON type. Results and helper arguments remain bounded.
- Dynamic Pluck uses one exact field, rejects sensitive field names and limits the input list to 1,000 rows. Mapped field paths with sensitive names are refused before lookup. Invalid operands leave the token unresolved.
- The combined workflow test resumes a two-item batch, applies the resume body to the expression of each item, and checks its result and lineage at the next node.
- The Studio expression catalog includes 38 helpers. Arbitrary JavaScript, Luxon, JMESPath and drag from the separate data views remain open in N05.

### Limits of per-node version pins (Phase 229)

- Schema 32 accepts an optional `node_version`. An unsupported version or a version that conflicts with the node settings is rejected before saving. Unversioned revisions retain the behavior implied by their original fields.
- Wait is the first node with two supported versions. Version 1 still allows an authorized editor to end a timed wait early. Version 2 additionally allows a wait without a deadline. The run's existing deadline and authorization rules still apply.
- A change creates a new workflow revision. Restart and replay use the saved version, without updating old revisions. Source type-version mappings during import and version-specific migrations for other node types remain open.

### Limits of compound durations and calendar phrases (Phase 230)

- Durations use positive integer components in descending order from days to seconds, up to 365 days. Jitter keeps its existing one-hour limit and applies only to repeating schedules.
- The parser accepts intervals, ISO instants and day/time phrases with explicit days and time. It rejects incomplete phrases and conflicting time zones. Local calendar times use the same rules as the matching cron.
- Equivalent one-shot aliases preserve pending or completed state. An intentional rearm uses the existing disable and enable controls. The reference corpus was reviewed at the pinned revision. [Hermes schedule formats](https://github.com/NousResearch/hermes-agent/blob/ce8adb94fa40ae36516894217f7359e12476a193/cron/jobs.py#L791)

On the same Codex Cloud instance, a pure debug-build benchmark with Rust 1.92.0 joined 1,200 rows on each side with 150 exact matches. Each run used three warm-ups and 21 timed calls. The baseline is the Phase 224 tree and the candidate is the Phase 225 tree. The serialized outputs matched byte for byte. The process CPU totals include the warm-ups.

| Metric | Phase 224 | Phase 225 |
| --- | ---: | ---: |
| Median | 65.18 ms | 7.06 ms |
| p95 | 80.23 ms | 7.33 ms |
| p99 | 101.78 ms | 7.37 ms |
| User CPU | 1,685.50 ms | 222.41 ms |
| Peak RSS | 10,112 KiB | 10,112 KiB |

The harness calls `apply_transform` directly. Build each revision with `cargo build --locked`, link the harness with that revision's `libreddington.rlib` and `libserde_json` using `rustc --edition 2024 -C opt-level=0`, and pass a file path for the serialized result. This measures the transform within one process. [Benchmark harness](../tests/benchmarks/item_merge.rs)

### Limits of error routing for expanded imports (Phase 209)

- First produced input applies to schema 32 legacy Joins. It selects the first successfully produced payload in declared port order. Synthesized Joins cover enabled Set and Template chains within the existing eight-port and graph limits.
- Unsupported mappings stay visible in the conversion report. An ambiguous external effect continues to stop before normal error routing. Phase 210 adapts compatible templates.

### Limits of HTTP reads on the first item (Phase 211)

- Phase 211 introduced GET for the first item. Phase 212 allows a batch of reads and retains the same private-host policy, permissions and empty input behavior.

### Limits of bounded HTTP read batches (Phase 212)

- GET dispatches sequentially under one timeout budget for the node's attempt, with a lease check before each request and the existing cancellation of the worker future. The worker measures each encoded result with its lineage and stops before the next request if the aggregate exceeds 64 KiB. Successful results are committed as a batch. A retry may repeat reads already made by the failed attempt, according to the saved retry policy.
- GET bodies, pagination and saved response files still use the legacy contract. Phase 214 supports a mutating HTTP request on the first item.

### Limits of item settings on imported Switch nodes (Phase 220)

- Import carries Execute Once for strict, case-sensitive first-match switches with compatible fallback mapping and an otherwise compatible item graph. The Plan remains static until it is explicitly published as executable. Always Output Data on the imported Switch still requires review.
- Phase 222 adds two editable item-routing modes to the Studio Switch. A Switch set to discard unmatched items has no default output. In the first-output mode, a populated default output suppresses synthetic items. When every output is empty and Always Output Data is enabled, the first declared port gets an empty item with input links. Existing revisions keep their saved output rules.
- An explicitly configured Switch error edge receives a bounded failure result. An empty successful batch uses the normal output policy.
- The reference for synthetic first-port output and input links is the source behavior in the audited n8n revision. Reddington's runtime and smoke implement and verify the editable rules independently. [Audited n8n source](https://github.com/n8n-io/n8n/blob/e0804bab8702a0a0313b632e4180f3a3cfff4226/packages/core/src/execution-engine/workflow-execute.ts#L2224-L2268)

### Limits of mutating HTTP item batches (Phase 219)

- The explicit ceiling is 2 to 16 requests. The full input count is checked before a request is sent. The node uses one approved run scope and checks the workspace and worker lease for each dispatch. Execute Once continues to use one item.
- Requests are sequential. The worker gives each transport call the remaining batch budget. It lets an admitted transport outcome settle its receipt. An input preparation error before the first dispatch can follow the saved retry policy. A confirmed or indeterminate prefix prevents the batch from automatically repeating after failure, including on local output overflow. A new explicit run has its own receipt scope.
- Phase 223 covers restart after the local peer receives position two. The laboratory advances the dead worker's lease deadline to avoid waiting for expiry. Position one remains acknowledged, position two remains indeterminate, and position three stays unsent. The exact cancellation boundary after acknowledging position one is covered in a deterministic store test, with no live timing assumption. Single and bulk replay of an unfinished batch with a possibly sent effect return a reconciliation error.
- Pagination and saved responses still use the legacy HTTP contract. The local test exercises controlled HTTP peers and the existing receipt and approval paths.

### Limits of deactivation in item workflows (Phase 218)

- Deactivation passes the existing inputs of a supported action. It creates no synthetic item for an empty input. Root nodes, conditions, Switch and Join keep their control semantics.
- A reactivated mutating HTTP step uses its saved settings and the normal approval and receipt path. Older saved revisions retain their own node states.

### Limits of named item Switch routes (Phase 217)

- Switch takes one branch per item. The run's item outputs carry the branch and its input links. Legacy Switch execution keeps its existing payload and trace.
- Phase 220 adapts a subset of imported Switch settings. The imported Plan stays static until explicit publication.

### Recovery qualification for a mutating HTTP item (Phase 216)

- The loopback laboratory observed the request before cancellation and verified that the client closed the socket. After a process restart, both an explicitly cancelled run and a killed worker retained the same operation ID. The crash check advances the persisted lease deadline in the test database to shorten recovery.
- An acknowledged response that exceeds the 64 KiB local output cap stops for reconciliation when a retry is configured. With zero retries, Continue reports the local failure. The peer saw one request in each case.
- A three-second run ceiling closes a held request whose transport timeout is fifteen seconds. The indeterminate receipt survives restart. These checks cover Execute Once on a synthetic peer. Phase 219 qualifies a separate, bounded item batch path.

### Limits of local item transforms (Phase 215)

- The listed transforms keep each value in its original workflow item. Split Out expands the nested list inside that item. The batch, including lineage, is capped at 64 KiB. Other transform operations use the legacy contract unless documented as supported in item mode.
- Auto mode skips the HTTP permission prompt only for a resolved batch of zero items. A single empty object remains an item. Every actual request still passes the HTTP dispatch authorization and workspace checks.

### Limits of HTTP receipts for the first item (Phase 214)

- With Execute Once, the existing approval and workspace checks apply. The driver persists the receipt at position one and settles it under its own transport timeout. It does not run under the outer timeout for read batches.
- A lost acknowledgement leaves an indeterminate result and requires reconciliation before another dispatch. Phase 219 adds the explicit item batch path. Pagination and saved responses remain outside both item adapters.

### Limits of item settings on expanded templates (Phase 210)

- The adapter evaluates templates against their current item and workflow variables. Cross-node scope and Transform operations such as Respond still use the legacy payload contract.
- A compatible imported chain selects the first input before any action and synthesizes an unpaired empty item at its final action if requested. The converter preserves the Plan gate and keeps warning about item flags on graphs with unsupported nodes.

### Limits of item settings in imported plans (Phase 208)

- Automatic transfer requires directly mapped triggers, Set nodes and conditions. Other imported graphs retain their existing conversion and report the item flags for review.
- The imported Plan can be saved and previewed using the static planner. Run admission requires a published revision with an executable policy. Mixed Plan and executable node policies are rejected for item graphs.

### Limits of item lineage (Phase 206)

- Item mode accepts schema 32 or later, up to 256 JSON objects per batch and the existing 64 KiB payload cap. Use it with triggers, Set, conditions, Join, Batch, sandboxed Code, and local template or Code loops. Versions saved without the option keep their single-payload semantics.
- Replay rebuilds the item links in the new run. Canvas shows the first 16 items per step, with exact zero-based indexes on each port. The saved run retains the full result under existing retention limits. Code supplies source indexes when it changes item count or order.
- External and as-yet unadapted nodes, partial execution, pinned output, disabled nodes, output schemas and static data in Code rely on legacy mode. An item Plan can be saved and previewed under the Phase 208 admission rules.

### Limits of workflow static data (Phase 205)

- Opt in per graph Code node. The Python sandbox receives at most 4 KiB of JSON per scope. The workflow and node scopes belong to the saved workflow in its workspace. Code previews, manual runs, workflow Chat and replays get scratch objects that are discarded.
- SQLite stages updates under the step lease and commits them with a successful live trigger run. When two runs change the same scope, one can receive a terminal state conflict. Outbound effects already settled during the workflow keep their existing receipts and reconciliation rules. The original n8n interface uses its JavaScript Code node. [Documented reference behavior](https://docs.n8n.io/code/cookbook/builtin/get-workflow-static-data/)

### Limits of named toolsets (Phase 204)

- A workspace can store up to 64 named sets. A set has up to 16 distinct native catalog tools. It is an editing aid and does not grant tool rights or pin external integrations.
- Versions of workflows and saved profiles contain the copied allow-list. Saving, editing or deleting a named toolset does not republish existing workflow revisions. Concurrent management changes use the saved toolset revision.

### Limits of inspecting effect receipts (Phase 203)

- Only the instance owner can use the receipt route. It requires a workspace matching the current workflow and omits receipts recorded before a workspace transfer. Response payloads, request arguments, credentials and endpoint URLs are outside the projection.
- Canvas replay and workflow-backed Chat show up to 25 receipts at a time. The view records no reconciliation decision and offers no retry, approval or compensation action. A standalone Chat conversation has no workflow receipts.

### Limits of durable HTTP receipts (Phase 202)

- The shared SQLite receipt covers POST, PUT, PATCH and DELETE in HTTP nodes, including each paginated POST request. It stores the method and position, with no URL, headers, body, credentials or external result. Earlier MCP receipts move into the shared store and remain visible through the existing read view.
- Loss of an unconfirmed response requires operator reconciliation. A restarted lease cannot start over after a request may have taken effect. An acknowledged response is evidence of a reply. It does not establish completion of arbitrary external work.
- A retry can continue after proven local pre-send failure if the node has no sent page to reconcile. Recovery does not resume pagination from a cursor or guarantee deduplication between separate workflow runs. The receipt does not add a peer-specific idempotency protocol. GET and existing HTTP authorization still follow their own policies.

### Limits of durable MCP receipts (Phase 201)

- The receipt is written under the existing SQLite worker lease before the native Agent or MCP Tool node dispatches `tools/call`. Recovery in the same run and node checks for a prior effect before asking the model to continue. An indeterminate outcome stops the workflow, including configured on-error continuation. An acknowledgment records that the connector replied. A timeout or lost worker leaves an indeterminate outcome and requires reconciliation before any retry.
- Arguments, result payloads and credentials are excluded. The receipt retains workspace, workflow, revision, agent, connector and tool references after ordinary run payload expiry. Catalog identifiers use a bounded format and other identifiers use a fingerprint. Earlier receipts remain effective without invented target details. No receipt retention policy is added here.
- Reconciliation is a human operation. A separate run or another connector entry point requires its own policy. External exactly-once guarantees depend on the connector. ACP, connector previews, `tools/list` and the separately governed MCP approval route retain their existing behavior.

### Limits of the native context window (Phase 200)

- The native windows use UTF-8 bytes, not model tokens. Direct Chat targets 8,000 bytes before attachments and retains an oversized current message in full at the expense of earlier history. Agent follow-ups budget the tool section separately from the original task. System instructions, attachments and provider limits still apply.
- Context selection keeps recent complete records and omits older material without generating a summary. An oversized tool receipt carries a bounded result preview in the model request. Workflow traces and loop protection still receive the full existing receipt history. Compact effect receipts include a stable position within the attempt and distinguish acknowledged success from an uncertain outcome. When a receipt is reduced, a later write or execution settles the step as stopped before dispatch. Reconciliation belongs to the operator. A manually started run is a separate attempt without cross-run idempotency.
- No ACP turn, external model service or token savings measurement was used for validation. The smoke checks what reached a local model stand-in.

### Limits of workflow favorites (Phase 199)

- Favorites are a browser preference. They are scoped to the signed-in operator (or local browser profile) and workspace, capped at 200 per scope, and are lost if this browser's site data is cleared. They do not sync across browsers or gate workflow access.
- The preference does not change stored workflows, server catalogs, revisions, exports or permissions. Workflow tags, folders, and selection conversion remain outside this phase.

### Limits of agent tool presets (Phase 198)

- Studio supplies three built-in presets. A selection saves ordinary tool IDs on the new profile or Agent node. Custom lists are editable, with no named custom preset catalog or changes to schema, permissions, or tool execution.
- An omitted node allow-list inherits the profile list. An empty list explicitly disables tools. Chat coverage applies to workflows linked to a conversation. Runtime tests use a local model stand-in.

### Limits of RSS and Atom feed reading (Phase 197)

- The existing Web Extract mode reads RSS channel/item feeds and Atom feeds with the standard Atom namespace. It returns up to 20 entries in source order. Dates are source strings. The 512 KiB fetch limit, XML tree limits, and the ordinary workflow payload budget also apply.
- RSS 1.0 RDF, full-content extraction, feed polling, deduplication, and triggering on new entries are outside this phase. A CSS selector applies only to HTML modes. Feed links and enclosures have no follow-up network calls.
- Tests use local HTTP and model fixtures. A feed fetched by a deployed Studio remains untrusted content and uses the configured permissions and network policy.

### Limits of workflow sticky notes (Phase 195)

- Markdown supports three heading levels, one-level ordered and unordered lists, emphasis and inline code. Preview renders HTML, links and image syntax as text and fetches no resources. There is no full CommonMark renderer.
- Chat opens the note editor for the workflow currently open in Studio. Edits use its existing draft and require saving a workflow revision. Notes are never submitted as workflow or model input. Canvas groups retain their current behavior.
- New documents may use four additional colors and `format: "markdown"`. Legacy plain text notes omit the format field. Workflow schema 32 and SQLite `user_version` 72 are unchanged.

### Limits of the SQLite filesystem capacity check (Phase 194)

- The check samples available space on the filesystem of the open SQLite database on Unix. The 64 MiB warning is a fixed advisory threshold. It does not reserve space, prevent a write, or predict future usage or account-specific quotas.
- In-memory databases, unusable filenames, failed measurements and platforms without the probe give a skipped check. Only the SQLite filesystem is measured. Separate mounts for artifacts, scratch space and backups are outside this check.
- The diagnostic sends no filesystem path to Studio and makes no provider request. No schema or migration change.

### Limits of run annotations (Phase 192)

- A run holds one shared rating, up to ten tags of at most 40 characters each, and a note of at most 1,000 characters. Changes do not record who wrote them or keep previous versions. Browser text is rendered as plain text. Server validation rejects recognized credential material and is not a general detector for all secrets.
- Workflow nodes and agent tools cannot annotate runs. Chat can edit annotations only for replies linked to a saved workflow run. These annotations do not provide arbitrary execution data or track time saved.
- Annotations follow the retention of the underlying run. Deleting the run also removes its annotation. Workflow schema 32 and SQLite `user_version` 72 are unchanged.

### Limits of stopping an agent that goes round in circles (Phase 191)
- **An agent that repeated itself and then finished may now fail.** Four
  calls in a row with nothing new end the step, where before it had until
  its iteration limit. There is no setting for it.
- Only the same call counts: one that changes a word of its arguments each
  time, or whose result holds the time, is not seen.
- An MCP call or a page that is looked at again and again for a change,
  and answers at once with none, counts as going round in circles.
- Results are compared as the model reads them, cut and redacted.
- What is final is not checked: no test or second look decides whether the
  agent did what it says.

### Limits of the commands an agent may not run (Phase 190)
- **It is for mistakes, not for an enemy.** A script written and then run,
  a path held in a variable, a glob such as `/et*`, an encoded text, or
  the same done from Python gets past it. What holds a hostile command is
  the sandbox (Phase 53), and the user the server runs as.
- Only `shell_run` and `compute_run`. An MCP server, a script operation of
  a plugin and a code node have their own bounds; a harness runs its own
  commands under its own requests for leave, which this does not read.
- The list is fixed, and nothing asks before a command that is not on it.
- Refused also where it would be right, such as formatting a new data disk
  of a rented machine: a person does that in a terminal of their own.
- Nothing looks at how full a disk is.

### Limits of editing an earlier chat message (Phase 189)
- What came after it is deleted, with no redo: there are no branches of a
  thread to go back to, but the forks made before.
- The text goes back to the message box and nothing is sent by itself.
  Until it is sent, it is only there: leaving the page loses it.
- Attachments of the message are not put back in the box.
- Not on harness threads, nor over a message that a harness was told.

### Limits of a persona for new chat threads (Phase 188)
- For chat threads only: agents, agent profiles, `llm` nodes, Side Chat
  and children of harness threads do not take it.
- One for each workspace, not one for each person.
- It is not in a workspace bundle: an imported workspace has none until
  one is set.
- A thread linked to a workflow holds its persona and uses it only when
  it is switched to a model.

### Limits of a library prompt put into a chat message (Phase 187)
- Only in the message box of a chat thread: not in the command box, Side
  Chat, a published app or a chat app such as Telegram, and an API caller
  uses `POST /api/prompts/{id}/render`.
- Eight prompts are listed, with no way to see more but more letters.
- The names to fill in are not asked for one by one: the first is
  selected, the others are found by eye.
- The message box holds 8,192 characters. A prompt that does not fit in
  what is left of them is not put in.

### Limits of taking back a chat message (Phase 186)
- What is taken out is deleted, the answer included: there is no redo and
  no list of earlier answers. To keep one, fork the thread first.
- Not on harness threads. An earlier message is taken back with all that
  came after it (Phase 189).
- What the message did is not undone: a run stays recorded, with what it
  changed or sent, and a model call that was paid for stays paid.
- The thread keeps the name it took from a first message taken back.
- "Ask again" is two requests, sent by the page. If the second does not
  reach the server, the message is back in the box and not in the thread.
- A text that is kept for its thread is held by the page: it is gone when
  the page is loaded again. Its attachments are not kept.
- With the answer to the second request lost, a message that arrived late
  may be in the thread after the page said that it may not have been sent.
- Models are asked at temperature 0: asked again, one may well give the
  same answer.

### Limits of a persona begun from the prompt library (Phase 185)
- A new thread has a persona only where the workspace has one for new
  threads (Phase 188).
- A thread holds a copy of the prompt, and does not say which one it came
  from.
- The library takes a system prompt of up to 8,192 bytes and a thread one
  of 4,000: a longer one can be chosen, and is refused when saved until it
  is shortened.
- A harness is given the thread's persona only where it begins a session
  without the thread's earlier messages, as before: one changed later does
  not reach a session that goes on.

### Limits of the monthly number of runs (Phase 184)
- A month is the calendar month in UTC. There is no other period, and no
  number per workflow or per person.
- Runs by hand count like the others, so a workspace at its limit cannot
  try a workflow either until the limit is raised.
- Each refused run is kept as a failed run with its input: a webhook that
  is called ten thousand times past the limit leaves ten thousand failed
  runs, which the run expiry clears like any other.
- A workflow's error workflow is a run too. At the limit it is refused as
  well, so nobody is told by it that the limit was reached.
- An idempotency key whose run was refused is answered with that refused
  run, also after the limit is raised: the caller needs another key.
- Runs only. The direct chat, the Arena and harness sessions start no run
  and are not counted.
- A store from before this phase is given, at its first opening, the runs
  it still holds: runs that were deleted before are not in the count, and
  each is counted for the workspace its workflow is in at that moment. A
  process of an older version on the same database counts nothing; mixed
  versions were not tested.
- One row a workspace a month, never pruned.

### Limits of a suggested thread name (Phase 183)
- It is asked for, one thread at a time. The first-message title and purpose
  use local text processing.
- **Local providers only.** A thread on a cloud provider cannot ask: the
  call is outside a workflow step, so nothing would count its cost, and
  the thread's first messages may be older than its provider. Local is
  what the provider says of itself: one entered as local with an https
  address elsewhere is taken at its word, here as everywhere.
- **The call is not recorded.** No page shows how many tokens a name took.
  This says nothing of the other chat calls, which have no ceiling and no
  line in the cost pages either.
- One call at a time and three a minute are for each thread and are kept
  in the server's memory: a restart forgets them, and many threads may ask
  at the same time.
- The 256 tokens are asked of the provider. One that ignores the setting
  is held by the bounds of every call (35 seconds, 32 KiB). A model that
  thinks at length before it answers may not get to a name within them.
- A caller that hangs up ends the call on this side; whether the model
  stops writing is up to its server.
- The name is what the model makes of the first exchange. A thread that
  moved on to another subject gets the name of its beginning.
- A harness thread cannot ask: it is renamed by hand.
- Tested against a scripted local model, not against a real one: how good
  the names are was not looked at.

### Limits of answering a webhook with a file (Phase 182)
- No file is chosen while the run goes on. `file_id` is the id of a file
  that was in the vault when the workflow was saved. A workflow cannot
  answer with a file the same run downloaded (`response_file` of an HTTP
  step), nor with one the call uploaded, nor with one it looked up: the
  store keeps no lasting record of which run made a file, and without one
  an id that came through the run is only a text the caller may have had a
  say in. n8n does this with the binary data of an item.
- Naming a file in a published workflow is the permission. There is no
  second question and no list of the files webhooks may hand over; a
  workflow imported with a file id in it asks for that file as soon as it
  is saved with its trigger.
- A workflow edited while a call is under way can refuse that call its
  file: the revision that ran and the published one both have to name it.
  The run does not say so; the caller's 500 `response_file_unavailable`
  does, without the reason.
- The look and the read are one step; the sending is not. A file whose
  bytes were read is sent, also if it is deleted a moment later.
- The whole file is read into memory to be sent (a vault file is at
  most 10 MiB). There are no range requests, no `ETag` and no
  `Last-Modified`; replies are `no-store`.
- In the headless Chromium used for the check, an image asked to be
  shown was shown and a PDF asked to be shown was saved as a download.
  Whether a browser with a PDF viewer shows one under the `sandbox`
  policy every webhook reply carries was not checked.
- The stored type is what the upload said or what the name's extension
  suggests; nothing reads the bytes to confirm it. The reply says
  `nosniff`.
- No signed-token (JWT) response and no error object: the matrix row
  stays `Partial`.
- Only a trigger that answers "when a respond step finishes" sends the
  file; in the other modes the step's output names the file and nothing
  is sent, as for any respond step.

### Limits of a cron line's seconds field (Phase 181)
- The scheduler looks for due triggers and routines once a second: a
  time is run up to about a second after it, more on a busy server. A
  line that names every second (`* * * * * *`) is one run a tick, not
  a promise of sixty a minute; how many it keeps up with on a loaded
  server was not measured.
- A trigger that is due is moved on one time per tick. One written for
  every second that was left behind (the server was stopped) runs once
  and is set to the first second ahead, as any schedule is.
- Where a named time of day does not exist on a day the clock is set
  forward, the line runs at the change, at its own seconds
  (`20 30 2 * * *` at 03:00:20); a time that comes twice runs the first
  time. The same rule as for five fields.
- With a jitter longer than the gap between two of the line's times,
  finding the next run reads every time within the jitter: 7,200 of them
  for `* * * * * * jitter:1h`. Measured on the 4 CPUs this was written
  on, in a release build: about 1 ms a look for that line (1.4 ms with
  a time zone before it), 0.1 ms for `*/10 * * * * * jitter:1h`, and
  under a microsecond without a jitter. One look is made when the line
  is saved and one each time it fires.
- Seconds are the first field, as in n8n and Quartz. Phase 235 adds an
  optional year and calendar operators to the native scheduler.
- A binary from before this phase refuses a line of six fields; a
  workflow or routine that carries one is refused there when saved.

### Limits of a workflow's own run count (Phase 180)
- The run is not taken at the moment it goes over the count: it is taken
  at the janitor's next pass (`REDDINGTON_JANITOR_SECS`, 30 seconds by
  default), and a pass takes no more than its batch. Between the two, more
  runs than the count have their content.
- "Do not keep at all" is not offered: one run is the least. A run is
  always listed, with its state, times and cost.
- Every run of the workflow that ended the same way counts: a replay, a
  run started by hand, a sub-workflow's run of it, a run of another
  revision, a run that already lost its content. There is no count for
  runs started by hand alone.
- Runs that ended in the same millisecond as the oldest kept one are kept
  with it, so more than the count can be kept.
- Removing the count from the workflow does not spare the runs that ran
  with it, and adding one does not reach runs that ended before it.
- What a run loses, and what does not go (the dead-letter queue's own
  copy of the input, backups, snapshots), is as written for the keep time
  of the instance.
- Each pass asks SQLite once per workflow with a count, per outcome and
  per different count among its revisions, for the end time of its Nth
  newest run. `runs` has no index on workflow and end time, so that
  question reads the workflow's runs; its cost was not measured on a large
  table. The 45 ms measured for Phase 108's look does not cover it.
- A workflow whose revisions ask for different things (a count on one,
  short minutes on another) has the runs of the more generous revision
  read again at every pass until they are due, up to its count of them.
- An older binary refuses a workflow document that carries a count, so a
  database written by this one cannot be handed back to it once a count
  has been saved.

### Limits of schedule jitter (Phase 179)
- `jitter:` only moves a time later, never earlier, and at most 1 hour.
  The amount is whole seconds.
- The amount is not random in the sense of unpredictable: it is worked out
  from where the trigger is (workspace, workflow, node) or from the
  routine's id, and from the time. Anyone who can read those can work out
  when it runs. It spreads load; it hides nothing.
- A trigger whose workflow or node is renamed, and a workflow imported
  under another id, draws other amounts.
- A line set, or turned on, within its jitter after one of its times
  may still run for that time: `0 9 * * * jitter:5m` set at 09:02 runs
  today if today's moved time (say 09:03:20) has not come. This is what
  lets a save between 09:00 and 09:03:20 keep the day's run, and it
  follows from nothing being stored.
- With a jitter longer than the gap between two of a cron line's times
  (`* * * * * jitter:5m`), times run out of their order, and two that land
  on the same second are one run.
- On an interval (`@every 15m jitter:30s`) each wait is lengthened, so
  the runs drift later than the interval alone would put them; as before,
  saving the workflow starts the wait anew.
- A time found due long after it (the server was down) runs once, and the
  next is the first still ahead: the hours missed are not made up, as
  without a jitter.
- A tick asked for a time ahead (`/api/triggers/tick` with `now_ms`) fires
  what is due by then and moves each trigger on by one time, as without a
  jitter.
- Not on `at:` or `in:`, which fire once. The older schedules of a
  workflow (`/api/schedules`) and the routines of an agent profile keep
  their own forms and do not read `jitter:`.
- The spread over many triggers was checked on twenty triggers and
  thirteen routines written alike, not measured on a loaded server.

### Limits of the doctor command (Phase 178)
- It reads the environment of the process it is run in, not the server's.
  Run it from the same shell, unit or container, with the same variables;
  a variable that is set for the server and not where the doctor runs is
  reported as not set.
- Six start-up settings are covered: address, members file, workers,
  sandbox, harnesses, limits. A start can still stop on one it does not
  read: public hosts, routine profiles, the schedule and webhook settings,
  the local model, embeddings, delegations, the MCP catalog and preview, and
  the effects policy.
- It mends nothing. There is no setup wizard.
- No call is made to any provider or outside service: a key variable that
  is set but holds a wrong or expired key is reported as set. The only
  connection it opens is to the server's own address, to say whether
  something answers there. ACP and harness providers are not checked
  beyond the harness settings being read.
- A database of an older layout is not checked further, because the doctor
  does not bring it up to date. Reading its layout changes nothing in the
  database file; SQLite may leave its `-shm` and `-wal` companions beside it.
- **The doctor is not read-only on a database of this layout.** It opens
  it as the server does (`SqliteStore::open`): the file is made owner-only,
  SQLite's write-ahead mode is set and its `-wal` and `-shm` companions may
  be made, and the write check commits one transaction to the file. That
  transaction makes a scratch table named `reddington_self_check`, writes
  one row, reads it and drops the table again: no table and no row is left,
  but the file is written (its schema counter moves by two), which is what
  proves that it can be. To look without any write, read the file with
  another tool; `reddington verify-backup` reads a copy.
- The write check is one transaction, taken for writing at once: a check
  that fails or a process that stops half-way leaves nothing, and a second
  check at the same moment (the command beside the Studio's **Run
  Self-Check**) waits for the first, up to three seconds, as it waits for
  the server's own writes. A wait longer than that fails the check with
  "database is locked", which says the database is busy, not broken.
- Anything already named `reddington_self_check` in the database (a table,
  view, index or trigger, in any letter case) is left as it is: the check
  fails, says so, and tries no write. Before Phase 178's correction it
  emptied and dropped a table of that name.
- SQLite's integrity check reads the whole file: on a large database the
  command, and **Run Self-Check** in the Studio, take as long as that read,
  and the Studio answers nothing else meanwhile.
- A damaged database may fail at the open, the read, the write or the
  integrity check, whichever meets the damage first; the fix is the same.
- The four new checks appear in `POST /api/system/self-check` for every
  caller of it: a client that expected exactly five checks sees nine.

### Limits of a schedule counted from when it is set (Phase 177)
- `in:30m` counts from when the line is first set on a trigger or a
  routine: when the workflow's triggers are registered with it, when the
  line is changed to it, or when the trigger or routine is turned on again.
  It does not count from when the workflow was written, and saving the
  same line again does not move it. To run it once more, turn it off and
  on, or change the length.
- The time it stands for is kept with the trigger or routine, not in the
  line: an exported workflow carries `in:30m`, and where it is imported the
  thirty minutes count from when it is registered there.
- A trigger that is deleted and registered anew counts anew, also when the
  first one had already fired.
- One unit per line (`in:90m`, not `in:1h30m`), whole numbers, from 1 second
  to 365 days. No time zone goes before it, and no `jitter:` after it
  (Phase 179 spreads schedules that repeat).
- As with `at:`, the server's scheduler looks once a second, and a time
  that passed while the server was down fires late.
- The older schedules of a workflow (`/api/schedules`) and the routines of
  an agent profile keep their own forms and do not read `in:`.

### Limits of replaying several runs at once (Phase 176)
- Each replay is a new run that does what the first did, side effects
  included: a message is sent again, a row is written again. The button in
  the Studio asks once for the whole list, not once per run.
- The call is not remembered. A caller that sends it again after a lost
  answer replays the same runs a second time; there is no idempotency key
  for it. The answer of a call that was taken lists each new run.
- The Studio's button sends one call at a time and never sends it again by
  itself, and after an unclear answer it says that runs may have been
  replayed. That is one page's care, not a guarantee: two tabs, two people
  or a script can still send the same runs twice, and a person who presses
  the button again after an unclear answer replays what did start.
- Under MCP supervision, who may make the call and by which way each run
  is admitted are shown by program tests that switch supervision on without
  its sandbox: the owner's call admits a supervised run, and an editor, a
  signed-out owner, no session, another sign-in's owner and a server with
  no sign-in are refused whole with nothing admitted. No run of this suite
  carries out a supervised tool step after such a replay: that needs the
  sandbox (bubblewrap), which neither this container nor the CI has, and
  stays open.
- The runs are admitted one after another in one turn at the database, so
  other writers wait for at most 50 admissions. A queue that fills up part
  of the way refuses the rest with `capacity`; those are sent again later.
- The button takes the failed runs the list shows (40 a page, more after
  **Load older runs**), the oldest 50 of them. It does not reach runs the
  list has not loaded, and there is no "replay everything this filter
  matches". Runs a person cancelled are not counted as failed.
- Runs are not deleted, one by one or in bulk: a run leaves the list only
  through the keep times.

### Limits of a wait ended by a call (Phase 175)
- The call is one of the Studio's own API: with members it takes an
  editor's or the owner's sign-in or API key. There is no address with a
  token of its own that an outside service could be handed without a key,
  as n8n's resume URL is. An outside service reaches it through something
  that holds an editor's key, or the workflow is built with a webhook
  trigger and a second workflow instead.
- A timed wait has an end, 24 hours at most. When no call comes the run
  carries on at that end as if the wait had been a plain one; the steps
  after it tell the two apart by `resumed`, which only a call sets. A
  node configured to wait for a signal was added in Phase 226.
- The call's body is kept in the run's steps, like any step output, for as
  long as the run is kept, and is handed to the steps that follow. It is
  at most 64 KiB and a key-shaped text in it is blanked first; anything
  else in it is kept as sent. Its headers, query and method are not kept.
- An input that already has a field called `resumed` has it replaced.
- A call is taken only before the wait's time, by the server's clock at
  the moment the call is handled. A call sent in time that is handled at
  or after that time is refused (409), and its body is not kept anywhere:
  the caller has to see the answer to know. While no worker is running, a
  wait whose time has come can be ended by nothing, a call included; it
  ends when a worker runs again.
- While a run waits on a person in another branch (`waiting_human`), a
  wait in it is not ended by a call: the answer is 409 until the form is
  answered. The wait's own time does not end it in that state either.
- Checked with the clock under test in the queue's tests and against a
  running server, a separate worker process included. Eight calls at the
  same moment were tried once per run of the smoke, not under load.
- The n8n conversion was written from the shape of n8n's exports. No n8n
  was run. `$execution.resumeUrl` in an expression is not rewritten, a
  wait until a moment in time is still a 1 second wait with a note, and
  the Wait node's own response settings (response code, data, headers)
  are not carried: the call here always answers with the run.
- The Phase 175 CI smoke exercises the API. The timed **Resume now**
  button was checked by hand in a headless browser. Phase 226 checks
  the signal wait's button in Chromium.

### Limits of typed form fields and of converted n8n form pages (Phase 174)
- Three types only: a number, a day, one e-mail address. There is no
  password field, on purpose: an answer is kept in the run's steps as it
  was typed. There is no file field, no time of day, no date with a time,
  no list of addresses, and no lowest, highest or step for a number.
- A number is read as a decimal number with an optional sign, fraction
  and exponent. `1,5`, `1 000` and digits of other scripts are refused,
  whatever the browser's language shows. A whole number beyond 64 bits is
  kept as a floating-point number and loses its last digits.
- A condition node compares whole numbers only: `12.5` typed into a
  number field is handed on as 12.5 and a `gt` test on it is false.
- A date is checked as a day of the calendar and nothing more: it is not
  checked against today, and it carries no time zone.
- An e-mail address is checked by its shape only (ASCII, `name@domain`,
  no display name). Nothing is sent to it to see that it exists.
- A converted n8n form page is answered in the Studio by someone who can
  open the workspace, not on a public page by whoever has the link. The
  converter does not publish anything. For a Form Trigger it gives an
  input schema in its report and publishes nothing either.
- n8n names an answer by its label; here it has a key made from the
  label, under `values`. Expressions further on that read the answers by
  their labels are not rewritten: the report lists the keys.
- The names of n8n's form parameters (`formFields.values[].fieldLabel`,
  `fieldType`, `requiredField`, `fieldOptions.values[].option`,
  `multiselect`, `formTitle`, `formDescription`) are those of n8n's
  exports as known when this was written. No n8n was run, and a form
  defined as JSON (`defineForm: json`) is not read.
- A title or description of a form that was an expression is replaced by
  the node's name and a fixed sentence.
- The published form's page was checked in a headless browser by hand,
  not in CI. Its fields are checked by the browser only: the server does
  not check a published form's answers against its input schema, as
  before.

### Limits of the reader wait on the Studio's own streams (Phase 173)
- A reader who is connected and never reads is tested in the program's
  own tests, with the body of the response held and a short wait, for
  the canvas stream (run still going, run ended with more text than the
  queue holds) and for the last event of a chat or Arena stream. It was
  not tested over a socket, for the reason given under Phase 169: the
  operating system takes megabytes before the server has to wait, and
  how many depends on the host. Through the real server the smoke checks
  readers who read, late ones too, and one who hangs up.
- Until the queue of 64 events and the connection's own buffers are
  full, nothing waits and nothing is given up on: a tab that stops
  reading a short answer is not noticed at all, and holds its stream
  until the run ends, the tab closes or the session is revoked, as
  before. What changed is that a full queue no longer holds the task for
  ever.
- The wait is for the whole stream, as for published streams: a reader
  on a link so slow that the writer waits more than that in all, over a
  long run, is cut off and opens the stream again (it then gets the
  text so far at once).
- A canvas reader given up on gets no `end` event and no event that says
  why: the connection closes after what was queued. The page reads the
  run's state from the run itself, as it does when a connection drops.
- Chat and Arena never waited for their reader while text is written (a
  reader that does not keep up misses text); that is unchanged. A reader
  given up on at the last event finds the reply in the thread, or the
  comparison in the Arena's list.
- One setting for every kind of stream. The streams of local inference
  (`src/inference.rs`) were already bounded by the turn's own deadline
  and are not changed. The event stream of a run's steps
  (`/api/runs/{id}/events/stream`) and the harness stream were not part
  of this change.

### Limits of the wait a model provider asks for (Phase 172)
- Checked against a stand-in provider on this host that answers 429 and
  503 with the lines named. No real provider was called: which of them
  send `Retry-After`, `retry-after-ms` or neither when a limit is hit was
  not seen.
- Only those two lines are read. Rate-limit lines of other names
  (`x-ratelimit-reset-requests`, `x-ratelimit-reset-tokens` and the like)
  and a wait written in the body of the answer are not.
- Only for OpenAI-compatible providers, and only where a failed call
  fails the step: the `llm` node, and the first call of an `agent` node
  without a fallback provider. Inside an agent's tool loop, a crew, a
  compare or a loop node a refused call is not waited for; a `router`
  passes on to its next provider at once. Chat, Arena and the published
  endpoints' own calls do not wait either.
- The wait belongs to one step. Other steps and other runs that call the
  same provider are not held back, so a workspace that sends many runs at
  a provider over its limit still sends each of them once before waiting.
- Five minutes at most, in whole seconds rounded up, and it does not add
  attempts: a provider that asks three times for five minutes ends the
  step after ten minutes of waiting. The limit is not a setting.
- A provider that asks for more than five minutes, or for longer than
  the run's `limits.max_seconds` leaves, is not waited for and not called
  again: the step fails at once. Nothing starts it again when the
  provider's time has passed; a person can, from the dead-letter queue,
  and a schedule or an `on_error` path can be built for it. A wait is
  not carried over to a later run or to another step.
- The time a run has left is counted from `limits.max_seconds` and the
  instance's ceiling only. A run with no time ceiling waits up to the
  five minutes, three or more times over.
- That a step asked to wait 300 s is given to no worker before then is
  shown with a clock under test (`tests/durable.rs`), not by waiting
  five minutes against the stand-in provider.
- A step that waits holds no worker, but its run counts as open, and as
  running against `limits.max_seconds`.
- The time shown as **Next try** in the run's event list is written when
  the retry is scheduled; it is not updated if the run is cancelled.

### Limits of copies on an e-mail and of the converted Send Email node (Phase 171)
- Checked against the stand-in mail servers of the Phase 158 smoke, in
  the clear. No real mail server was used: whether a given provider
  accepts a message with hidden copies as written here was not seen.
- A hidden copy is hidden from the other readers of the message, and is
  not in the step's output: no node after it, no run view and no answer
  to a caller of a published workflow, a webhook or a calling workflow
  names it (checked for each of those, as JSON and as a stream). It is
  not hidden from the workspace: the address is kept in the clear in the
  notification's record, which anyone signed in may read (the `viewer`
  role too), and in the workflow as its author wrote it.
- The other addresses of a message (`from`, `to`, `cc`, `reply_to`) are
  in the step's output as before, and so can be in an answer to a caller
  when the workflow's last node hands them on. Every reader of the
  message sees those lines too.
- Where a line is filled from the run's input (`{{input.audit}}`), the
  address is in that input as well, wherever the input goes. This change
  is about what the notify node adds.
- Ten addresses in all, not ten a line. Where the lines come from a run's
  input, whoever starts the run chooses who gets the text, as before.
- Still plain text only: no HTML, no attachments, no display names, ASCII
  addresses, no OAuth2 sign-in to the mail server.
- The converter's names for the Send Email node's settings come from the
  shape of n8n exports as known to its author; no n8n was run and none of
  its source was read. A node in a shape not foreseen is converted as far
  as it is understood, and the report says what was not.
- A converted node never sends on its own: it is a dry run that reads
  `N8N_SMTP_URL`. "Send and wait for response" is not converted.

### Limits of an OpenAI-shaped request sent again (Phase 170)
- The limits of Phase 163 hold here too: the key makes the start of a run
  happen once, not what its steps do outside; it is known while its run is
  kept; a repeat is counted as an invocation and does not pass the release
  gate or the capacity check again.
- A request sent again with `stream: true` after the run has ended gets
  the answer in one piece, not in the pieces the first caller saw.
- What makes two requests "the same" is the input the workflow receives
  (the messages, and for a response its instructions). `stream`, `model`
  parameters the endpoint ignores (`temperature` and the like) and the
  choice between the two OpenAI-shaped endpoints are not part of it.
- A caller that sent this header before was ignored; it is now held to it.
  A client that reuses one key for different requests gets 409.
- The MCP endpoints, chat, Arena and every other write still ignore the
  header.
- Tried with a stand-in model on the same machine and six requests at
  once; no OpenAI client library was run against it.

### Limits of answers sent while they are written (Phase 169)
- Text is live only for a workflow that ends in one `llm` node. An `agent`,
  `crew` or `router` node at the end, a node after the model node, an output
  schema, another output field, or any branch in the workflow: the answer
  arrives in one piece when the run ends.
- No step, tool-call or progress events are sent to the caller, only text.
- With a worker in a separate process the text crosses through the database
  and arrives in batches, a little later (measured in the smoke, not tuned).
- A stream ends when the wait ends: 20 seconds without new text and without
  the run ending give `error` (`run_unfinished`); the run itself goes on.
- A webhook in stream mode does not read `respond` steps: status, headers
  and body are those of the stream.
- The stream is one HTTP/1.1 response of server-sent events. There is no
  WebSocket form and no resuming a broken stream (`Last-Event-ID` is not
  read); a caller that lost it reads the run, or sends the request again
  with its `Idempotency-Key`.
- Checked against a stand-in model server on this host, with a browser and
  with Python's HTTP client; not against a real provider, a proxy that
  buffers responses, or a real n8n export with a streaming webhook.
- A caller who is connected and does not read is given up on after 30
  seconds of waiting in all (`REDDINGTON_STREAM_READER_WAIT_SECS`). That
  is checked in the program's own tests with the body of the response
  held and never read, a short wait and the worker and model played by
  the test. It was not checked over a socket: how much the operating
  system takes before the eight-event queue fills depends on the host
  (measured on the build host, a local connection took 1.7 MB from a
  writer whose reader had a 1 KB receive buffer and 4.3 MB with the
  default one, before the writer was made to wait), so a caller who
  stops reading is noticed that much text later, and most answers are
  shorter than that. Until
  then, and for the wait itself, the stream's task and its place among
  the readers of the run's live text are held; the run, the count of
  calls and the trigger's history are not.
- The wait is for the whole stream. A reader on a link so slow that the
  writer spends more than that waiting for it, over a long answer, is cut
  off too, and reads the rest from the run.
- The Studio's own streams were not changed in Phase 169: a run's tokens
  in the canvas (`/api/runs/{id}/tokens/stream`) and the last event of a
  chat or Arena stream waited for their reader without a limit. They
  have the same wait since Phase 173 (its limits are below).

### Limits of one time zone for a whole workflow (Phase 168)
- A run reads the zone of the revision it was started with, for all of
  its steps and when it is replayed. The workspace's variables are not
  kept that way: a step reads their values as they are when it runs, as
  before.
- A child workflow run by a `subworkflow` step is read at its newest
  revision, and so is its zone; the parent's zone is not handed down.
- A step run by a worker of this program knows its run. A caller of the
  library that fills a text by workflow id outside a step in progress
  (`interpolate_workflow_text`, `prepare_http` and the like, without
  `set_step_spend`) gets the newest revision's zone.
- The expression preview reads the zone of the newest saved revision,
  though the example data it shows comes from the latest run, which may
  be of an older revision.
- A registered schedule keeps the zone it was registered with. A newer
  revision in another zone does not move it until the workflow's triggers
  are registered again (**Register / Sync Trigger** in the Studio).
- The schedule of a workspace routine is the routine's own: it does not
  take the zone of the workflow it runs. Write `TZ=` in its line.
- A date a step is given without an offset (`2027-01-04 09:00`) is still
  read as UTC and then shown on the workflow's clock; it is not read as a
  time on that clock.
- `$today` is the date as text, not the instant of midnight.
- The expression preview reads the zone of the saved workflow. A zone
  typed in the Studio and not yet saved is not what the preview shows.
- The Studio checks only the shape of what is typed; whether the host
  knows the zone is answered when the workflow is saved.
- The zone database is the host's. Two hosts with different versions of
  it can disagree about a zone whose rules changed between them.
- The row of the parity matrix stays `Partial`: there is no setting for
  whether runs started by hand keep their data.

### Limits of a webhook whose callers sign the time with the body (Phase 166)
- Two forms only, Stripe's and Slack's. Other timestamped schemes (Svix's
  `webhook-timestamp` with a base64 key, Twilio's signed address, a key
  pair as Discord uses) are not covered.
- The window is 300 seconds either way and cannot be set. Inside it a call
  sent again is let in again: no delivery id is remembered. The smoke shows
  this.
- It depends on the server's clock; nothing checks that clock.
- No real sender was used. Signatures in the tests are made with Python's
  `hmac` in the forms the two services document; a delivery from Stripe or
  Slack was not received, and Slack's address check (the `challenge` it
  sends when an address is first set) is the workflow's to answer.
- The acceptance of a time five minutes old and the refusal of one older
  are checked against a running server with times a minute inside and
  outside the window; the exact edge is covered by Rust tests with a given
  clock.
- Not together with `files`, as for the body-only signature.

### Limits of a webhook whose callers sign the body (Phase 164)
- HMAC-SHA256 of the body alone (for a time signed with the body, see
  Phase 166). Senders that sign the address (Twilio) or use SHA-1 or a key
  pair are not covered.
- No protection against a call being sent again unless the sender signs a
  time (Phase 166): no delivery id is remembered. The smoke shows a call
  let in twice.
- Not together with `files`.
- The test URL (a call taken while an editor listens) goes through the
  same check in the code, but was not exercised with a signed call.
- No real sender was used. The signatures in the tests are made with
  Python's `hmac` and with a published test vector (RFC 4231), in the forms
  GitHub and Shopify document; a delivery from either service was not
  received.
- The body is read, up to the size a webhook takes, before the caller is
  known, as for the other sign-ins of a webhook without files.

### Limits of a published request sent again (Phase 163)
- Only `POST /api/run/{slug}`, `POST /api/runs` and, since Phase 170,
  `/v1/chat/completions` and `/v1/responses`. The MCP endpoints, chat and
  every other write ignore the header and act again.
- It makes the start of a run happen once. What the run's steps do
  outside (an HTTP call, a notification) is not made to happen once by it:
  a run that is replayed from the dead-letter queue, or a step that is
  retried, acts again as before.
- The answer to a request sent again is the run as it stands then. If the
  first request is still running after the 20 second wait, both get 202
  and the run's id, and the caller reads the run later.
- A key is known while its run is kept. Once the run's content has been
  removed by retention the key is refused; once the run row itself is gone
  the key starts a new run. No separate time limit can be set for keys.
- A request sent again does not go through the release gate or the queue's
  capacity check again, and is counted as an invocation.
- Two requests at once were tried with two connections on one machine, not
  under load; twelve at once, half of them through the run API with the
  same text, with one connection each to one file.
- The key's space follows the *name* of the variable the publication's
  sign-in reads. Changing the token in that variable does not change it: a
  key used with the old token is still answered to whoever has the new one.
- A client that sends a request again across a change of the
  publication's sign-in starts a second run.
- The two other internal uses of a run's key are as they were, ids in the
  run API's space: a checkpoint continuation (`resume-<checkpoint>`, which
  refuses a key held by a run that is not its own) and an MCP tool call's
  run reference (looked up together with where the run came from). An
  operator who may start runs can still pick those texts as keys.

### Limits of the monthly limit that stops model calls (Phase 162)
- It holds workflow steps only. The direct chat, the Arena, the side chat,
  the workflow generator and harness sessions call models without being
  counted or stopped by it.
- It is not exact. Cost is an estimate (four characters a token, the price
  typed into the provider), and steps that run at the same time do not see
  each other's spend until they end: the month can close above the limit.
- No paid provider was called in the tests. A provider that charges must be
  reached over https, so the smoke writes the month's spend into the
  ledger and checks that steps are refused; the refusal between two calls
  of one step is covered by Rust tests only.
- A month is the calendar month in UTC, and a spend is counted in the month
  it was written in (`workspace_month_spend`), whenever its run began. A
  step's spend is written when its attempt ends: a step in progress over
  the last midnight of a month is charged whole to the new month, and the
  calls it makes after midnight are still held to what the old month had
  left when it was handed out. There is no other period and no limit per
  workflow or per person. The number of runs is limited apart from this
  (Phase 184).
- A store from before the month table is given, at its first opening by
  this version, what its spend rows hold, each in the month it was last
  written in. A process of an older version writing to the same database
  afterwards would charge no month; mixed versions on one database were
  not tested.
- The month's sums are kept when runs are deleted, and are never pruned:
  one row a workspace a month.
- A run stopped by the limit is a dead letter like any failed run; nothing
  queues it for the next month.
- It is not a hard financial ceiling, and must not be described as one:
  nothing is reserved before a call, and nothing is reconciled against a
  provider's invoice.
- A spend stays with the workspace it was written in. Rows kept before
  that was written are placed, once, in the workspace their workflow is in
  when the store is first opened by this version: where they were really
  spent is not known. A workflow moved between the handing out of a step
  and the writing of its spend is counted in the workspace it arrived in.
- The older per-step estimate (`month_cost_usd`, the status of a budget
  that only reports) still follows the workflow's present workspace.
- No call of the API found in this review moves a saved workflow to
  another workspace (the store function that does is called at a
  workflow's first revision); the smoke makes the move in the database.
- The check reads one row (the workspace's month) when a model step is
  handed out in a workspace with an enforced limit, and a write of a
  step's spend reads its earlier figure and adds the difference to that
  row. Neither was timed.
- The crossing of a month's end is tested with the clock the tests pass
  to the queue (31 January to 1 February, a wait for a person, the
  answer), not by waiting for a real one.

### Limits of the export, import and audit commands (Phase 161)
- Workflows only. Variables, credential profiles, data tables, prompts and
  skills travel in a workspace bundle or a package from the Studio, not
  through these commands.
- No credential export: the store holds names of environment variables,
  never values.
- An import of several files is not one transaction. Every file is checked
  before the first is written; if a write then fails (the workflow changed
  under it, the disk is full), the earlier files stay written and the
  output lists them. That path was reached in tests only by breaking the
  check on purpose.
- `import --replace` on a workflow someone is editing in the Studio makes
  their next save answer "revision conflict", as any other save from
  elsewhere would.
- An import registers no webhook or schedule. A workflow brought in by
  `import` does not answer its webhook or run on its schedule until its
  triggers are registered in the Studio, and after `--replace` a trigger
  registered earlier keeps its old path and schedule until then. No command
  registers triggers.
- `export --all` leaves the files of deleted workflows where they are.
- Whoever can run the commands can read and write the SQLite file: no
  sign-in is asked, and the audit log names the actor `cli`, not a person.
- Not tried against a store of thousands of workflows, nor on Windows
  (the whole-file replace is a rename in the same folder).

### Limits of the list of runs (Phase 160)
- No filter by data a workflow attaches to its run (n8n's custom
  execution data), no saved filters, no deleting or retrying several runs
  at once.
- No total: a page says nothing about how many runs match. The drawer
  offers older runs while the last page was full, so the button can show
  once more than needed.
- The date fields of the drawer are on the browser's clock and the list
  shows UTC.
- The query walks the runs from the newest. With a filter that few runs
  match, on a table of very many runs, it reads far; it was timed on none.
  No index was added.
- Checked in a browser by hand (headless Chromium, not in CI).

### Limits of "its own workspace, or none" (Phase 159)
- The earlier note here counted fourteen places that fell back to the
  `default` workspace; a search of every use of the lookup found eighteen,
  and a nineteenth of another shape (a model step that read files of every
  workspace). All are changed.
- A workflow that was never saved is still in the default workspace: the
  editor previews drafts there, or in the workspace the preview names.
  "Never saved" is read as "has no revision".
- The failure this closes does not happen by itself: nothing in the
  product removes a workflow's row. The test removes it from outside. No
  failure of the lookup by a storage error (a damaged page, a full disk)
  was produced; the code path is the same, the cause was not exercised.
- A step whose workspace cannot be read is not failed with a reason: the
  worker cannot settle it, the queue retries it and the run ends in the
  dead-letter queue as `lease_attempt_limit` after about fifteen seconds.
  The reason is in the server's log line, not on the run.
- Workspaces separate data; they are not a sign-in boundary. Roles are for
  the whole instance, so a member who may read one workspace may read all.
  This change keeps a step from crossing workspaces by accident, not a
  person from doing so on purpose.
- Places that take a workspace from the caller and default it when none
  is given (`?workspace_id=` on the API, `--workspace` on the CLI) are
  unchanged: that is a default the caller can see, not a failed lookup.

### Limits of a response kept as a file (Phase 155)
- Checked against a local server that sends files, not against a real API.
- A kept file stays in the File Vault after the run: nothing removes it
  with the run, and the history retention settings do not cover the vault.
  A workflow that runs on a schedule fills the vault (256 files a
  workspace) unless files are deleted; the step then fails with the reason.
- The file is stored and its step finished in one database call, for a
  step that is still leased. A step whose lease was lost is run again by
  the queue, as every step is: the request is sent again, and the other
  side sees it twice. The file of the lost attempt is not kept.
- Cancelling a run stops the request in flight, so "cancelled before the
  step was settled" is checked end to end only that far; the refusal to
  store for a step that is no longer leased is checked by a Rust test.
- The response is read whole into the helper's memory and written to a
  temporary file before it is stored: up to 10 MiB, not a stream, and the
  bytes are on disk twice for a moment.
- The File Vault keeps the text it can read from a file (text, CSV, JSON,
  PDF) in the database, with what reads as a credential blanked out, as it
  does for an upload. The run itself records no content.
- The type is what the other side says it is. Nothing checks that a file
  named `.pdf` is a PDF.
- cURL's `-o` and `-O` are not imported as a response file.

### Limits of form bodies in the HTTP node (Phase 154)
- Checked against a local receiver that reads what arrives, not against a
  real API. Services differ in what they ask of a multipart body (field
  order, a `filename*` for names outside ASCII): stored file names are
  ASCII, so only the plain `filename="…"` form is written.
- A file is read whole into the helper's memory before it is sent: up to
  10 MiB of files per request, not a stream. The upload has the node's
  `timeout_ms`, 30 s at most.
- A part cannot carry headers of its own, and a multipart body cannot be
  sent page after page.
- `body_form` fields are sent in the order of their names, not the order
  they were written in: a service that signs the body in written order
  needs `body_text`.
- The editor takes the two forms as JSON text, like the node's headers; it
  has no row-by-row form builder and no file picker.
- Import cURL does not bring a file part (`-F name=@file`), nor a part
  with a type of its own (`;type=`).

### Limits of the webhook test call (Phase 153)
- Listening is in the memory of one server process. A restart forgets it,
  and several servers behind one address do not share it: the test call
  has to reach the server the editor asked.
- A test call is a real run of the saved workflow. There is no dry run:
  steps that send or write do so.
- The call is taken from whoever passes the trigger's own checks. On a
  webhook with no secret that is anyone who can reach the server during
  the two minutes, as on its live URL.
- A caller who gives up before the run ends is shown as received without
  an answer status; the run goes on.
- The captured request is kept ten minutes after it arrives, then dropped.
  Test Fire replays its body only, not its headers or query.
- Checked with a browser by hand (four steps, header unchanged); the
  browser check is not in CI. The two-minute expiry is covered by unit
  tests with their own clock, not waited for in the smoke test.

### Limits of the OpenAPI document (Phase 152)
- It covers 24 operations a program uses, not the whole API. The Studio's
  own routes are not described.
- A workflow is described by its outer shape; the fields of each node kind
  are not in it, so a client generated from it cannot check a workflow
  before sending it.
- Streams (`stream: true`, MCP is plain JSON) are described as text, not
  event by event.
- The test checks that what the document says is true of the server, with
  a small checker of its own for the part of JSON Schema the document
  uses. It does not check that the server answers nothing else. An
  outside validator (openapi-spec-validator 0.9.0) accepted the file once,
  by hand; it is not run in CI, and no client was generated from it.
- 24 of the 116 answers it lists are not provoked by the test (a full
  queue, the test gate, a run past its keep time, a run longer than the
  wait, a member with no role of the Studio).
- `info.version` is the crate's version, `0.1.0`: the document is not
  versioned apart from the server.

### Limits of the responses route (Phase 151)
- Text in, one text message out. No images, files or audio; no tool calls
  of the caller's own, no `function_call` items in the output, no
  reasoning items, no structured output by schema.
- Nothing is stored: no `GET /v1/responses/{id}`, no cancel, no
  `previous_response_id`, no conversations. The id is the run's number
  with a prefix; the run itself is read in the Studio.
- Request settings a workflow does not take (`temperature`,
  `max_output_tokens`, `reasoning`, `text.format`, `metadata`…) are read
  past without a warning.
- `cached_tokens` and `reasoning_tokens` always read 0: they are not
  counted apart.
- A caller who waits gets `504` after 20 seconds without the answer; with
  `stream: true` the wait is extended while the model writes.
- `x-should-retry: false` stops the official OpenAI SDKs from retrying.
  Another client that retries a `502` by itself still starts another run.
- A stream that ends in `response.failed` has already sent text; a client
  has to drop it.
- Checked by hand with one client (the official Python SDK, 3.76.1). Not
  checked with the JavaScript SDK or an agent framework.

### Limits of the MCP endpoints (Phase 150)
- Tools only. No resources, prompts, completions, sampling, elicitation,
  logging, progress notifications or tool-list change notices.
- No stream: a call is one HTTP request that waits up to 50 seconds. A
  longer run is read later with `run_result`; the caller has to ask, and
  has to keep the `run_ref` the call gave: there is no other way back to
  the run through MCP (a member finds it in the Studio by its number).
- `notifications/cancelled` is accepted and ignored: a run a call started
  goes on when the caller gives up. It can be cancelled in the Studio.
- No OAuth for MCP clients. A client needs to send a bearer token it was
  given: an editor's API key for `/mcp`, the publication's key for
  `/mcp/{slug}`.
- A workflow is a tool only once it is published, and each workflow has
  one publication. There is no separate switch for MCP: what is published
  is reachable over `/api/run`, `/v1/chat/completions`, `/app` and `/mcp`
  alike.
- On `/mcp` a member of the Studio calls a publication without its key:
  an editor can already run any workflow.
- Arguments are not checked against the tool's input schema; they become
  the run's input as they are, as on `/api/run/{slug}`.
- At most 200 tools are listed per endpoint, without pages.
- The answer of a failed run gives its end state, not the step's failure
  text; read the run in the Studio.
- Agents and agent profiles are not exposed as tools, only workflows (an
  `agent` node inside a published workflow is).
- Checked by hand with one client (the official Python SDK, 2.4.1). Not
  checked with a desktop or coding assistant, nor through a reverse
  proxy or a public host name.
- Without sign-in and with the server bound beyond loopback, `/mcp` is as
  open as the rest of the Studio's API.

### Limits of a workflow's keep time (Phase 108)
- The least is one minute, and the run is still listed afterwards: this
  is not n8n's "do not save", which leaves no trace of the execution.
- The content is there until the janitor's next pass after the minute,
  and the removal is the one of the instance's keep time: overwritten
  pages in the live database, nothing said about backups or snapshots
  (see Phase 50 and Phase 100).
- A setting does not reach back. To remove the content of runs that ended
  before it was saved, use the instance's keep time.
- The dead-letter queue keeps its own copy of a failed run's input, to
  replay from. An open entry holds it until someone resolves it; a
  resolved one goes with the instance's trace keep time, if one is set.
  `failure_minutes` does not reach it.
- No setting per trigger or per manual run, and no setting for chat
  messages, trigger history or notifications that mention the run; those
  follow the instance's keep times.
- A manual run from the editor is a run like any other: with a short
  setting its outputs disappear from the canvas view after the minutes.
- The look reads every run of a workflow that has a setting about once an
  hour and the recent ones each pass. Its query, run on its own at
  200,000 runs of one workflow, took 45 ms and 165 ms. Not measured
  inside a serving process, beyond that size, nor with many workflows
  that each have a setting.
- A process that starts looks at every run of those workflows once; with
  workers in processes of their own, only the server's janitor does this.

### Limits of API keys (Phase 107)
- A key's scope is a role, editor or viewer. There is no scope per
  resource or per workflow: an editor key can do everything an editor can,
  which includes starting any workflow, whatever its nodes do.
- A key is made in a terminal on the server's machine and taken in by a
  reload or a restart. There is no button or API call that makes one, on
  purpose: no key travels over HTTP.
- The key is not stored: one that is lost is replaced, not recovered.
  There is no rotation in place either; make a new key under another name
  and remove the old one.
- No record of when a key was last used beyond "in use" in the members
  list (a request in the last 30 minutes), and no rate limit per key.
- The end of a key is judged by the server's clock. A session a key has
  open is timed from when it was opened, so a clock set back by hand does
  not extend that session, and one set forward does not end it before its
  30 minutes.
- People and keys share the sign-in file: 32 entries and 16 KiB together.
- A sign-in file with a key in it stops a server from before this phase
  from starting.
- Checked against a real server with real processes; not checked with a
  running Prometheus or a CI system.

### Limits of the metrics page (Phase 106)
- With sign-in on, the page needs a session token (30 minutes) or an API
  key (Phase 107).
- No numbers per workflow, workspace or provider, and no histograms of
  run or step duration.
- Model use covers workflow runs only: direct chat, the Arena and agents
  outside a run are not in these counters.
- `reddington_guard_events_total` and the process numbers are those of the
  process that serves the page; a separate worker process has its own and
  they are not on the page.
- Each read counts runs by state over an index and sums the spend ledger.
  Measured on a database of 200,000 runs and 200,000 ledger rows (this
  container, warm cache): 60 to 100 ms per read. Not measured beyond that.
- The format was checked by a strict reader written for the smoke test,
  not by a running Prometheus.

### Limits of the run keep count (Phase 105)
- The count is for the whole instance. There is no count per workflow or
  per workspace, so one busy workflow can push the data of a quiet one out.
- A run can lose its data minutes after it ended, if that many runs ended
  after it. There is no minimum time a run's data is kept.
- Rows stay: the count bounds the data runs carry, not the number of rows
  in `runs`, `steps` and `events`.
- Each janitor pass finds the oldest kept run by sorting the ended runs by
  end time; no index covers it. Measured on a database of 200,000 runs of
  about 1 KB each (204 MiB, warm cache, this container): 0.13 to 0.25 s
  per pass for the new query, beside 0.09 s for the Phase 100 query. Not
  measured on larger databases or cold storage.
- The limits of the run keep time (Phase 100) apply unchanged, among them:
  removal is from the live database files, not from backups.

### Limits of pagination in the HTTP node (Phase 104)
- The items of all pages must fit one step's output: 64 KiB together with
  what the run already carries. Past that the step stops with `more: true`;
  it does not continue in a later step by itself.
- Each response is still read up to 32 KiB; a larger JSON page fails the step.
- The page setting goes in the query. APIs that take a cursor or a page
  number in the request body or in a header are not covered.
- There is no expression for "is this the last page": the stop rules are an
  empty page, no next page named, the ceiling, a status outside 2xx.
- A retry of the step starts again at the first page.
- `more` after `max_pages` means the API was not asked further, not that it
  certainly has more.
- Tried only against a local stand-in API; no real paged API was called.
- The fields in the node editor were checked by hand in a headless browser;
  no browser test for them runs in CI.

### Limits of the time ceiling (Phase 103)
- It is wall-clock time since the run was admitted. Time waiting for a
  person or in a wait node counts; there is no way to exclude it.
- A run ends up to about a second and a half after its ceiling: the check
  runs once a second and a worker notices within a third of a second.
- A call that is dropped is hung up on from this side. Whether the provider
  or the remote server stops its own work is theirs to decide. The dropped
  call is counted with its prompt and, for an `llm` node, the text received
  by then; for `agent`, `crew`, `router`, `compare` and `loop` the text of
  the dropped call is not counted.
- A sub-workflow run has the ceiling of its own workflow, counted from its
  own start; it also ends when its parent is stopped.
- With no server, worker or `reddington run` process running, nothing is
  checked: a run asleep in a wait node is stopped when a process starts.
- The name `settings.executionTimeout` comes from the format of n8n exports,
  not from a running n8n.
- The editor field was checked in a headless browser by hand; no browser
  test for it runs in CI.

### Limits of date functions in a time zone (Phase 83)
- The zone is written in each token; there is no workflow-wide or
  instance-wide zone for expressions, and `{{$today}}` is always the UTC day.
- `date` has no zone of its own: put `date_in` before it.
- At Phase 83, the transform node's difference did not use the zone's calendar. Phase 108 adds this to the transform; there is no `date_diff` expression function.
- A zone name needs the operating system's time zone database, as schedules
  do; where it is missing, the token stays in the text as written.
- The converter adds `date_in` only after `$now`; a date that n8n read from a
  field in the workflow's zone is not touched.

### Limits of running up to a node (Phase 82)
- The nodes that lead to the chosen node run again on every such run; their
  output from an earlier run is not reused. Pin a node to keep its output.
- A step that is not run is stored as `succeeded` with the flag `not_run`,
  and counts as a succeeded step where steps are counted. The run itself is
  an ordinary run in the history, in analytics and in budgets.
- A condition, switch, join or `mcp_pure` preview outside the part that runs
  still decides its branch.
- The request is not part of the workflow: it cannot be set on a webhook, a
  schedule, a published app or a subworkflow node.
- One node per run: no "run only this node" with the input of an earlier run,
  and no run from a node onwards.
- In the split view the canvas zoom controls can lie over a node after
  **Fit**; the ▶ button of that node cannot be clicked until the editor view
  is chosen again. Seen in the browser check, not fixed (layout).
- Checked in a headless browser by hand (12 of 12 checks); no browser test
  for it runs in CI.

### Limits of the converted Merge node (Phase 81)
- The join hands on each branch's payload under `inputs`; it does not append,
  combine by key or choose a branch as n8n's Merge modes do. Steps after it
  need their field paths changed by hand.
- A loop that returns into a Merge is cut, not converted to a `loop` node.
- A node other than a Merge with several incoming connections still keeps
  only the first.
- Checked against exports written by hand from n8n's documented format, not
  against a running n8n.

### Limits of condition tests (Phase 80)
- Numbers in a comparison are whole numbers; `120.5` is neither greater nor
  less than anything here.
- A group of tests holds comparisons only: no group inside a group, so AND
  mixed with OR takes two condition nodes.
- `matches` is a `*` / `?` pattern, not a regular expression, and every text
  comparison is case-sensitive.
- A test compares one field with a fixed value, not with another field.
- The tests of a group are written as a JSON list in the node editor; there
  is no row-per-test form.
- The switch node and the filter operation keep their own, shorter lists of
  comparisons.

### Limits of date operations in a time zone (Phase 79)
- At Phase 79, `date_diff` counted months and years in the initial fixed offset. Phase 108 adds explicit named-zone calendar differences while preserving elapsed-unit and fixed-offset behavior.
- `{{$now}}` and `{{$today}}` stay in UTC; since Phase 83 the function
  `date_in` reads a moment on a zone's clock.
- "Nearest" rounding compares distances before the result is put back on the
  zone's clock: within an hour of a change of clock it can pick the other side.
- A date text without an offset is still read as UTC, not as a time on the
  zone's clock.
- The same dependence on the machine's time zone database as schedules.

### Limits of schedule time zones (Phase 78)
- Zone names depend on the operating system's time zone database: a workflow
  saved with `TZ=Europe/Lisbon` is refused on a machine without the database,
  and two machines with different versions of it can disagree about a future
  change of rules. A zone file is read once per process.
- The zone belongs to each schedule. There is no time zone setting for a whole
  workflow, and `$now`, the date operations and the next-run preview stay in
  UTC (the date operations take a fixed offset).
- Checked against the database of this build's test machines only: each zone's
  next run is compared with Python's reader of the same files, and the clock
  changes with fixed dates of America/New_York. A schedule has not been left
  running across a real change of clock.
- No seconds field, no `L`, `W`, `#` or `?` in a cron line, and Sunday is `0`
  or `SUN` in a range (`7` alone is also read).
- A zone whose clock is set back across midnight by an amount that is not a
  whole number of days can give a `*` line its runs slightly out of order on
  that one night; no zone in use today does this.

### Limits of the node controls (Phase 77)
- Phase 94 adds modifier-click and select-all for moving several nodes together.
  Duplicate, copy, paste and delete still work on one node, not a selected group;
  rectangular selection and group-to-subworkflow are not implemented.
- Every node needs one node before it, so a copy cannot be left unconnected as
  in n8n: a duplicate hangs from the same node as its original and a pasted
  node from the selected one.
- The copied node is kept in the browser's storage for this address, not on the
  system clipboard: it cannot be pasted into another browser or a text editor.
- A condition, a switch and a join cannot be deactivated. There is no "run up
  to this node".
- The canvas run view does not mark a skipped node differently from one that
  ran; the timeline and the events do.
- Checked in a headless browser by hand (9 checks); no browser test for these
  controls runs in CI.

### Limits of the webhook options (Phase 76)
- JWT sign-in verifies HS256 only. A token signed with a key pair (RS256,
  ES256) is refused: the crate has no public-key code and adding it is a
  dependency decision for the owner. Issuer and audience are not checked by the
  trigger; they are in `webhook.jwt` for the workflow to check. A token with no
  `exp` claim does not expire.
- The allowed-address list reads the connection's address. `X-Forwarded-For` is
  not read, so behind a reverse proxy the list cannot tell callers apart.
- The raw body is text: bytes that are not UTF-8 are replaced, and there is no
  binary or multipart body. There is no separate test URL for a webhook.
- Checked against this server and a headless browser only; no real identity
  provider issued the tokens.

### Recorded in Phase 75 and not fixed
- More than a thousand agent runs going at the same moment, each with a
  sandbox of its own, are still refused a sandbox: only ended runs make room.
- An unpinned routine's permission mode is still applied by publishing its workflow again. Phase 98 blocks admission of a pinned non-plan routine when the pinned workflow-level mode differs, and records a blocked history row. Node overrides and child workflow modes remain unchanged.
- An OpenAPI document in YAML with a line starting `*` or `&` inside a block of
  text is refused; convert it to JSON first.

### Recorded in Phase 74 and not fixed
- Preflight does not call a provider to see whether it answers: it warns when
  the provider has no address, and a provider with an address that is down
  still passes. Phase 85 rejects ACP workflow provider references statically;
  direct harness chat is unchanged.
- A note of an agent's memory whose embedding failed three times is not tried
  again until the note is edited; the semantic search says the index is
  incomplete.
- The stored texts of skills, goals, kanban cards and routine titles are not
  checked for credentials when saved (prompts and workflows are).
- The compute checks ran against an `sshd` on the test machine, not a remote
  host.

### Recorded in Phase 73 and not fixed
- A step still hands on at most 64 KiB. Outputs of `web_extract`, `http` and
  `media` are cut to fit and say so; the limit itself is not raised, and other
  nodes whose output does not fit still fail (`code`, `transform`, `llm` and
  `mcp_tool` among them).
- A node with a retry policy of its own retries every failure, one that cannot
  pass on a second try included (a JSON response that is too large).
- Files uploaded before Phase 73 keep the rows stored with them, unredacted
  and unbounded; the `media` node cuts them when it runs.
- The `media` modes `extract_text` and `vision_payload` still give the same
  output; `parse_table` differs from them only in what is kept when the file
  does not fit.

### Recorded in Phase 72 and not fixed
- A run keeps the input it was started with as it was given, a credential typed
  into it included (`runs.input`, `steps.output`). The checkpoint node now
  redacts what it copies; the run's own record is not changed. Do not put keys
  in a run's input: name an environment variable instead.
- A checkpoint node at the instance's limit of 512 replaces only the oldest
  checkpoint that same node made. With none of its own, the step still fails.
- Analytics count a compare candidate as a call whether or not its provider
  answered, and count nothing for a node that was skipped; counts shown before
  this change for the same history are different.
- A backup placed by copying (a file system without hard links) is not placed
  in one step: a crash during the copy can leave a partial file, which
  `verify` refuses.

### Found by the review of the engine and not fixed

- **Imports are rehearsed, not transactional.** A workspace bundle is checked
  by a pass that writes nothing before it is written (Phase 69), but its parts
  are still separate transactions: a storage failure in the middle leaves a
  partial import. Phase 89 rehearses the package's new table definitions, duplicates and cumulative capacity before the bundle writes; it does not make `.reddington.json` import transactional.
- **Private-address checks and the connection use separate DNS lookups** in the
  HTTP and web-extract helpers, so a name that changes its answer between the
  two is not caught.
- **Routine permission mode (A7, partial Phase 98)**: conflicting pinned workflow-level modes are refused before admission with a blocked history row. Unpinned modes still use republication; a per-run permission overlay remains unimplemented.
- **Step output limit of 64 KiB** is easy to exceed with `web_extract` on
  non-ASCII pages; the step fails instead of trimming.

## Measured runtime figures

Measured once with `tests/runtime_benchmark.py` on a release build
(`cargo build --locked --release`, rustc 1.92.0) in a 4-vCPU Linux container
(Intel Xeon 2.1 GHz, 16 GB RAM), fresh SQLite database on local disk. The
workflow is a chain of 20 `set` nodes: it measures the queue and the store, not
models or network calls. Numbers from another machine will differ; they are a
baseline, not a comparison with any other product.

| Setup | Median run | p95 run | Runs per second | Server memory (RSS) after |
| --- | --- | --- | --- | --- |
| 1 client, 1 worker, 50 runs | 118 ms | 143 ms | 8.4 | 27 MB |
| 8 clients, 1 worker, 200 runs | 871 ms | 1015 ms | 9.1 | 31 MB |
| 8 clients, 4 workers, 200 runs | 791 ms | 893 ms | 10.1 | 32 MB |

- The server accepts connections about 65 ms after start and uses about 25 MB before any run.
- A restart finds the finished runs intact in about 25 ms.
- Run latency includes the benchmark's 20 ms polling interval.

What the figures show: a 20-step run costs about 110 ms, roughly 6 ms per
step, and throughput stays near 9–10 runs per second (about 180–200 steps per
second) whatever the number of clients or workers. Steps that only touch the
store are serialized on SQLite's single writer, so extra workers add little
for them. Workers help when steps wait on something else (a model, HTTP, an MCP
server): `tests/studio_phase40_channels_workers_smoke.py` checks that slow
steps overlap across four workers.

To repeat: `REDDINGTON_WORKERS=4 python3 tests/runtime_benchmark.py --build release --runs 200 --concurrency 8 --nodes 20`.

## Operational protection

A security audit of member management, worker streaming and data retention,
with its fixes, adversarial tests and before/after measurements, is in
`docs/OPERATIONAL_PROTECTION.md`. Its section 7 lists what is still open and
needs the owner: encryption at rest, which keep times to run with (the
mechanism for chat, traces and the audit log is there, off by default),
retention of runs, and per-user limits. Section 9 covers run ceilings
(tokens, cost and steps per run) and the release gate that holds a published
workflow to its tests; both are off unless set.

## Parity with n8n, Cloudroom and Hermes Agent

`docs/PARITY_MATRIX.md` lists, row by row, what Reddington has, has in part or
lacks against those three products, with the file that shows each `Has`, and
the gaps in a suggested order. It is a reading of their documentation and
source, not a test of them. No parity is claimed beyond what its rows show.

## Before a release

Done on this branch:

- [x] All phase smokes and the browser audit green in CI
- [x] `CHANGELOG.md` with what changed and the known limits
- [x] Secret hygiene checked by the smokes: no key, token or password in API responses, exports, packages or the SQLite file
- [x] Migrations bring a fresh database to 60; upgrades from `user_version` 1, 9–14, 27 and 59 are covered by Rust tests. Upgrades from versions 28–58 are not tested one by one

Needs the owner:

- [ ] Approve the release and its version number (the roadmap says `v1.0.0`; the crate says `0.1.0`)
- [ ] Open and merge `consolidate/v0.1-editor` into `main`, then tag
- [ ] Confirm the license for the release (the repository declares Apache-2.0)
- [ ] Try the integrations against real accounts: MCP presets, OAuth2 with a real provider, Telegram, Slack, Discord and WhatsApp (Evolution API). They were only run against local stand-ins
- [ ] Decide on the known limits in `CHANGELOG.md` that need a new dependency (Discord inbound, signed packages, WASM plugins)

### Limits of agent calculator (Phase 96)
- Decimal arithmetic uses binary64, not exact decimal accounting; no functions or exponent notation, no code evaluation. Explicit tool allow-list, permission and iteration limits still apply. Direct-model chat is unchanged; linked workflow chat shares the canvas agent runtime. Tested against a local model stand-in.

### Limits of imported calculator agents (Phase 97)
- Only the recognized enabled Calculator sub-node attached to the recognized n8n AI Agent is mapped to a native tool. Other tools, memory and unsupported calculator syntax are not converted; the import remains in plan mode. Provider selection and downstream output field follow Phase 84. The unit tests and stand-in smoke cover a genuine native tool invocation, not execution against n8n or a real model.

### Limits of profile route checks (Phase 99)
- Review E-P3: the resolve endpoint now actually resolves profile defaults using the workflow-agent selector. This is configuration only; it does not test model connectivity, authentication, performance, a harness, or node-specific overrides. The shared Explorer shows this distinction. The older deterministic and delegation fixture entries are still separate from persistent profiles.

### Limits of numeric input expression arguments (Phase 105)
- Only the five existing binary arithmetic functions accept an unquoted `input.path` second operand; it must be a JSON number. No coercion, arbitrary expressions, variable-reference arguments, JavaScript, new n8n arithmetic translation or conditional execution. Existing literal behavior and arithmetic bounds remain.

### Limits of explicit skill activation history (Phase 106)
- Enables and disables are recorded atomically and repeated same-state requests are no-ops. Historical gaps are not backfilled. Creation, content editing and rollback still use their existing separate snapshot path; this phase does not claim atomicity for those paths. Rollback never changes activation.

### Limits of evaluation regex dialects (Phase 107)
- Legacy cases keep their historical grammar, including literal parentheses and bars. Grouped mode adds groups and alternation but not full PCRE, JavaScript, counted repetitions, lookaround, backreferences or flags. Bounded state-set matching produces an explicit incomplete failure on input/work exhaustion. Actual matching uses the full supplied text within these bounds; no result is silently truncated to fit. Other evaluation assertions and model dispatch are unchanged.

### Limits of date differences on a named calendar (Phase 108)
- Only whole calendar months and years use the explicit zone's changing clock. Seconds through weeks are elapsed durations, not counts of wall-calendar days or weeks. An explicit named zone previously accepted manually now has corrected month/year results. A zone still needs the system's TZif database. The converter still accepts only one difference unit; no workflow-wide default zone or expression `date_diff` was added.

### Limits of drag expression mapping (Phase 109)
- Native mapping drag is limited to tokens from the existing Map Data popover and supported visible fields in the same editor context. The node input pane, table view and functions are not drag sources. Drop inserts the expression, not the preview value; the whole-node catalog uses the same existing shape-based redaction as leaves, not a new universal secret scanner.

### Limits of SKILL.md interchange (Phase 110)
- Only portable name, description and Markdown instructions are exchanged, with deliberately limited scalar front matter. No external file or script is loaded; no authorization or activation is imported. Explicitly enabled skills remain governed by the existing tool allow-list. The import and its first version are atomic; Studio content edits now also preserve activation and record history atomically; legacy create/update/rollback paths retain their known limitations. Real external skill repositories were not exercised.

### Limits of agent tool-loop failure settlement (Phase 111)
- A limit, empty final answer or follow-up model failure becomes a failed step, never synthesized success. No automatic retry of a stopped loop, since tool actions may already have occurred. Existing explicit error routes and run-budget ceilings are preserved. Tool history is best effort after a fenced settlement; there is no distributed exactly-once or rollback guarantee.

### Limits of the native task list (Phase 112)
- Task state is agent-reported planning data scoped to a single tool-loop attempt. It is not an externally verified completion, cross-run memory, or a durable task queue. Normal tool traces remain available; a new attempt starts empty.

### Phase 113: Git-seeded thread projects

- Qualification target: root Linux runner, real local Git, two distinct sandbox users and independent repositories seeded from an operator-reviewed bundle; the ACP peer is a fixture. Reopening retains the first thread's local commit; the second starts on the approved commit. Wrong commit, writable seed, replaced project directory and sandbox removal are exercised by the new smoke.
- Operator must provide a root-owned canonical bundle path outside writable directories/mounts, no secrets in the seed, and a full commit SHA. No remote connectivity, automatic Git push, setup or teardown scripts, real external harness credentials, memory cgroup or production deployment is qualified by this phase. The previous Hermes and multi-host PostgreSQL gates remain separate.

## Phase 114 — Reserve ACP turns before admitting messages

The prior path checked the in-memory busy flag, read the thread and inserted its user message in separate database calls, then acquired the harness turn inside the spawned stream. Two concurrent sends could therefore both enter the transcript before the losing stream was refused. The regular thread PATCH also did not check the active harness turn.

Admission now reads the thread and ACP provider snapshot, reserves the thread, and inserts the user message within one store-lock operation. The reservation is carried through the assistant/error persistence; the actual ACP dispatcher cannot claim a thread late or turn a previously admitted ordinary model request into an ACP turn. Non-streaming ACP guidance remains compatible. Thread updates, deletion and harness mode changes check the active reservation under the same store lock. The background stream uses the caller's audit context. Sandbox files and removal of chat sandboxes use the same reservation; a stale janitor observation is refused if the row changed. No lock is held across the model call except the existing per-sandbox lock and the lightweight in-memory reservation.

A simultaneous send which loses the reservation receives HTTP 409 before writing a user row. Editing a thread or changing permissions during its ACP turn is refused, including while waiting for a permission card. The reservation lasts until reply persistence, not until a slow subscriber drains SSE. This is not a durable prompt queue or exactly-once delivery: the browser disconnect still ends the harness turn under the existing policy. Durable event replay, background execution and prompt queueing are subsequent work. No workflow schema or SQLite version change. The real harness and Hermes isolation gates remain unqualified.

Validation target: Rust exclusivity test for turn/maintenance reservations, static contract, and a new smoke racing two actual HTTP stream requests against a stand-in ACP peer, checking one admitted message, HTTP 409 for competing mutations, denial of the pending tool request and a subsequent successful turn. No real harness account or paid resource.

## Phase 115 — Durable ACP turn receipts and interrupted-attempt recovery

A real streaming ACP request with an enabled provider now creates a running receipt in the transaction that inserts the user's message and derives its initial title. The receipt is keyed by that user message, with a per-thread unique active index. It stores identifiers, provider, state and timestamps only, not a duplicate prompt, reply, command, token or ACP resume identifier. Non-streaming guidance and other model/workflow calls do not create receipts.

A completed or stopped harness stores its scrubbed reply and terminal receipt in one transaction. Cancellation without text and setup errors settle without inventing an assistant message; protocol failure is recorded as failed rather than completed. If storage cannot settle a running receipt, the active index fails closed until recovery. One Studio HTTP server per canonical local database owns an OS-locked sidecar (`.studio-harness.lock`); a second Studio fails closed even if it uses a different port. Separate workers and headless commands do not take this authority. On Studio startup after binding the listener (not when a separate worker or command opens SQLite), a running receipt is marked interrupted and its ambiguous ACP resume identifier is cleared. No old permission is delivered and no turn is automatically replayed. Thread/message deletion and existing chat retention also remove the associated receipts through foreign keys.

The existing thread harness state returns its most recent receipt as `last_turn`; the existing Harness field identifies an interrupted attempt. SQLite user_version 68; no new workflow schema or dependencies. The transport is still tied to its browser stream: durable token/event history, reconnection to a running turn and detached execution are NOT delivered by this phase. Nor is survival of an external process across restart, cross-machine migration or the Hermes isolation gate claimed.

Validation target: Rust transaction and fence tests, contract checks, and a server smoke with a fake ACP peer that kills the server while a permission is pending, verifies that a second server cannot recover the live receipt, then verifies interrupted receipt and stale-permission refusal at restart, starts a new session, exercises successful and cancelled terminal receipts and deletion. No external account or paid resources.

### Phase 116 — ACP turns that outlive the browser

A streaming chat request can opt into `background: true` only for an enabled
ACP provider. The Studio uses this option for harness threads; ordinary model
and workflow streams, and ACP clients that omit it, retain their previous
disconnect behaviour. The turn holds its thread reservation and the original
login authority while it runs. The server checks revocation/expiry during the
turn and refuses new permission answers once that authority is revoked.
Explicit stream cancellation remains available. The harness state returns
`background_stream` and current pending permission cards to an authorized
Studio caller. After reload the UI polls that state, offers the pending cards
and Stop, and loads the stored transcript when the turn settles. The Phase 115
receipt still records process interruption rather than automatically launching
a replacement. No live replay or historical token/thought recovery, queue,
steering, restart continuation, real harness account or new service. Tested
with a stand-in ACP peer on the real Studio server, disconnecting the client
while permission is pending, approving through another request, stopping and
revoking the original login. No schema, migration or dependency change.

## Phase 117 — Bounded replay of active ACP events

Opted-in background ACP turns expose a bounded in-memory event window at
`GET /api/chat/sessions/{id}/harness/events?stream_id=…&after=0`. The caller must
have ordinary Studio chat read access and the matching still-authorized turn;
the stream ID is a fence, not authentication. Each retained event has a
sequence; `next` is the high-water cursor and `gap` explicitly reports a missing
prefix. A cursor ahead of the turn is invalid, another stream or ended turn
is not found. Only 64 simultaneous windows are allocated, each at most 128
serialized events and 64 KiB of accounted event bytes (not a process memory
limit). If no window can be allocated, background execution remains available
and its status reports replay unavailable. Source events are the same scrubbed
events sent to the existing SSE client. No event contents are written to SQLite
or telemetry. A reconnected Studio polls the window, renders a bounded live
text preview, shows gaps, and continues to use current permission cards and
the final transcript rather than replayed permissions. Window data disappears
when the reservation ends (including server restart). No terminal history
replay, native harness journal, queue, new dependency or schema change.
The real-server smoke uses a stand-in ACP peer to test a reconnect, monotonic
cursor, expired and wrong-turn refusal, eviction and settled transcript.

## Phase 118 — FIFO of explicit ACP follow-up prompts

While an opted-in background ACP turn or its queue is active, an editor or
owner can submit a text-only follow-up at
`POST /api/chat/sessions/{id}/harness/queue` with `{ "content": "..." }`.
The request returns 202 with a queue ID, not a chat message or completed run.
A single driver per thread admits prompts in order through the ordinary
streamed ACP admission and durable receipt transaction. No ordinary send can
overtake pending prompts; permission-mode changes, thread changes/deletion
and chat sandbox maintenance are fenced until the queue is empty.
The original login and audit actor remain attached to an item; expiry or
revocation removes it before launch. Provider/harness identity and permission
mode are checked again; an unsuccessful admission is reported, never retried
automatically. An editor may cancel their own waiting items, an owner any
waiting item; an item already being admitted must be stopped through its turn.
The queue supports up to eight pending prompts of 8 KiB per thread, 64 thread
queues, and eight recent admission/cancellation/failure records per queue;
idle queues may be evicted. Queue text and authority live only in process
memory, with no new persisted secrets, automatic replay, restart survival,
attachment support, editing, reordering or steering. The Studio offers
Queue prompt next to Stop and shows pending items and cancellation outcomes.
An admitted item is not proof of successful execution; its ordinary turn
receipt and transcript remain authoritative. No schema or dependency change.
The real-server smoke exercises FIFO, actual user/reply rows, cancelled and
revoked prompts, competing direct send and mode change, and queue cleanup
against the stand-in ACP peer, not a real provider account.

## Phase 119 — Edit and reorder waiting ACP prompts

The queue item route accepts `PATCH` with exactly one of
`{ "content": "new text" }` or `{ "move": "up" }` / `{ "move": "down" }`.
Text is checked by the same bounded prompt validator as enqueue. Only the
original actor with a still-active original login may edit the prompt; an
owner cannot change a prompt that will execute under someone else's
authority. An editor can swap adjacent waiting items belonging to that editor;
an owner can reorder any waiting items. No one may change or move an item
being admitted, displace another item that is being admitted, or move beyond
the queue ends. The existing lock serializes updates with the driver's claim,
so a changed item is not admitted under a stale copy. Provider, origin,
permission mode and creation IDs are unchanged. The queue exposes per-item
capability flags used by the chat's edit and move controls. The real-server
smoke proves the changed order and text in the actual admitted messages
and refuses cross-actor edits and unfair editor moves. Only a stand-in ACP
peer, not a real harness account; no persistence, steering, schema or dependency
change.

## Phase 120 — bounded terminal ACP event metadata

When an opted-in detached ACP turn settles, its available Phase 117 window is projected to sequence and event type plus boolean session-resume or permission decision. No raw token chunks, thought text, tool data, IDs, permission options or transport/login credentials are stored. The ordinary scrubbed assistant reply remains the textual transcript. Archive, terminal receipt and assistant message (if any) share a transaction. A failed storage attempt never becomes a successful reply.

The thread harness state lists `archive_ids`. Authenticated operators can read `GET /api/chat/sessions/{id}/harness/turns/{user}/events`; the user-message ID must belong to that thread. The chat message expands read-only recorded event metadata; prior permissions never become actionable. The response has `next`, `gap` and `events`. Oldest windows are evicted beyond 1024; each archive is capped at 128 events and 64 KiB; deleting a thread cascades its windows. SQLite user_version 69, no workflow schema or dependency change.

This is not a native harness journal, full text event replay, live crash recovery, restart continuation or teleport. It only records the suffix available when a turn settles; no provider account, external service or real ACP harness was exercised. Unit tests and `tests/studio_phase120_harness_archive_smoke.py` exercise the SQLite bounds, privacy projection, receipt ownership, cancellation and restart of the Studio with a local stand-in.

## Phase 121 — ACP negotiation and protocol write deadlines

The operator's `turn_seconds` is a wall-clock ceiling for the ACP process from spawn, including negotiation (maximum 60 seconds, also bounded by the remaining turn). Every JSON-RPC frame write is capped at the smaller of two seconds and the remaining deadline; cancellation retains its bounded two-second grace. If a write fails or may have emitted a partial frame, the transport is poisoned and the ambiguous ACP resume ID cleared. The process/group is terminated using the existing cleanup path, a failed turn is recorded, and the thread can run a new attempt. This does not include Git preparation before process spawn; it is not a token/cost quota, resource isolation proof or the separate Hermes gate.

Rust unit tests cover the write deadline calculation. `tests/studio_phase121_harness_deadline_smoke.py` uses a deliberately stalled ACP subprocess (negotiation and a small full pipe) and verifies the failure, process cleanup and successful fresh turn in the same thread. No native harness accounts or paid services are needed. No schema, dependency or UI change.

## Phase 122 — reviewed ACP context compaction

An idle thread with an enabled ACP provider and no queued prompts can apply a manually written or locally drafted context briefing. The `POST /api/chat/sessions/{id}/harness/compact/preview` endpoint takes an explicitly chosen enabled callable local provider with zero configured input/output cost; it makes one real model call outside the database lock, returns a draft and its exact message anchor, and does not apply it. It refuses inputs beyond 256 new messages or 32 KiB and does not silently truncate a draft. A review can also be written manually, without any model call. The local designation and configured cost are not a verification of the operator's external billing arrangements.

`POST /api/chat/sessions/{id}/harness/compact` takes `through_message_id` and `summary` (up to 4,000 UTF-8 bytes), rejects stale previews, secret-shaped text and running/queued turns, persists the summary and clears the native resume ID in one transaction. The original messages, receipt history, permission mode, sandbox and Git project remain unchanged. On a fresh ACP session, the summary replaces the covered transcript in context; newer messages keep up to 4,000 trailing bytes and the active user's message is excluded by its receipt. The chat conversation exposes a secondary “Compact context” panel with explicit review and confirmation. SQLite user_version 70; workflow schema and dependencies unchanged.

This is text briefing for a new session, not native harness context compaction, automatic compaction, process teleport, deletion or in-place rewind. Unit/contract tests and `tests/studio_phase122_harness_compaction_smoke.py` exercise the local model call, stale fence, actual new session context, transcript preservation and deletion after restart with local stand-ins only.

## Phase 123 — fence ACP prompts to the original provider configuration

The process-local waiting queue holds the exact configured non-secret model provider snapshot (including revision, creation and configuration identity, model tier/classification and locality) alongside the original login and mode. Admission rejects a revised, removed or replaced provider, even when its ID and harness name are unchanged. No message or receipt is inserted for that refused item. The queue records a safe explicit failure reason and continues with later independently accepted prompts whose configurations still match. The old turn, already actually admitted, is not retroactively replaced. No secret values are retained and nothing is persisted in SQLite for the queue.

Rust tests verify the snapshot fence. `tests/studio_phase123_queue_provider_fence_smoke.py` updates a provider's classification during an active fake ACP turn, verifies that the old waiting prompt is refused and a new explicitly queued prompt actually runs. No schema, dependency, real harness account or paid service change. The queue is still process-local and not restart-durable.

## Phase 124 — recover waiting ACP prompts without replaying authority

Waiting prompts now have bounded SQLite recovery drafts (eight per thread, 512 total across all threads, including inert recovered drafts). Their text, original actor, mode, order and fingerprint of the non-secret provider registry snapshot are retained, never the login token or authority. Cancelling and editing/reordering live prompts also updates their draft. Startup recovery occurs under the Studio authority lock and marks surviving entries as inert. No harness process or pending prompt is automatically relaunched.

The chat lists recovered drafts separately. Only their original actor, authenticated again with editor or owner access, may use “Requeue at end”; this appends to the current live queue, not ahead of other live prompts. An owner can inspect/discard but cannot execute someone else's draft. An unchanged provider configuration and permission mode are required; if changed, discard and submit a fresh request. A new ordinary turn can run while recovered drafts await explicit reauthorization. Hidden drafts still count against capacity. An admission transaction consumes the corresponding draft, inserts the user message and starts its durable turn receipt together; a crash before commit preserves the draft and one after commit leaves only the receipt. Storage failures never cause automatic admission retry; if a durable row survives a storage error, restart Studio to inspect it. Thread deletion cascades to the drafts.

SQLite user_version 71. Workflow schema and dependencies unchanged. The smoke uses a real Studio and fake ACP, kills Studio with SIGKILL twice, verifies inert ordered drafts, original-account authorization, atomic consumption, receipt interruption, absence of duplicate messages and deletion. This does not resume a native harness process, restore a login, guarantee delivery across external tool side effects, or qualify the real Hermes isolation gate.

## Phase 125 — cumulative ACP protocol-time allowance

With `REDDINGTON_HARNESS_THREAD_SECONDS` set to a whole number from 10 to 604800, a chat thread can reserve no more than that many ACP protocol seconds in total. Unset by default. Every known ACP admission from this phase records the full granted allowance even when the cap is unset, so enabling or lowering it later uses that accumulated count. Previous phases have no historical reservations. The grant is the lower of the configured harness turn duration and remaining allowance; less than ten seconds remaining refuses admission before any user message, receipt or queue transfer is committed. A remaining ten seconds grants a ten-second timeout instead of the larger configured one. The original definition's program, arguments, Git seed, model classification and location do not change. The grant is carried on the in-memory turn reservation only after the database write and is used by the existing protocol deadline/CPU-time path; no default fallback can launch a known ACP turn without a valid grant.

The count is conservative: it reserves the entire grant, never refunds unused time, and remains charged across cancellation, failed launches and server crashes. It bounds the sum of authorized protocol deadlines, not measured wall-clock time including Git preparation, scheduler delays, cancellation grace and process cleanup; it is not cgroup isolation, a billable cost or model-token counter. Queue entries compete for the remaining allowance at admission, and a rejected draft is not converted into a user message. The Studio shows the current count, cap and next grant in the chat and disables new sends when exhausted, while Stop stays available. Thread deletion removes the count; another independent thread has its own allowance, so this is not an instance-wide quota. No real harness service was contacted. Hermes's pinned route and isolation gate remain unchanged.

SQLite user_version 72; no workflow schema or new dependency. The Rust test checks atomic rollback, separate threads and persistent bounds. The real Studio/fake ACP smoke restarts after consuming the first grant, proves the next actual protocol deadline is shortened and a subsequent send is refused, and verifies that two waiting prompts cannot both consume the final grant.

## Phase 126 — isolate and report run-time watchdog failures

The existing one-second run-time watchdog used to abort an entire pass when reading a single revision or settling a single overdue run failed. It also discarded the resulting error at the caller. The sweep now evaluates each open run independently, keeps checking the others when one revision cannot be read, and attempts the remaining overdue settlements even if one fails. A run is counted as stopped only after the same existing terminal transaction commits; an ancillary refresh error cannot undo a committed stop.

The latest completed sweep's failed-check count appears in `protection.run_time_watch_unresolved` and degrades `/api/system/health` while nonzero. `protection.counters.run_time_watch_failures` is cumulative for the process; a successful subsequent sweep clears the current health issue but not this counter. A total sweep error contributes one incomplete check rather than pretending all runs were evaluated. The process logs a bounded, generic diagnostic on first failure, every 60 consecutive failures and recovery, without revision contents, run identifiers or raw errors. These are process-local watchdog diagnostics, not proof that an external worker's own watchdog is healthy or that an unresponsive watchdog can be detected. The existing deadline, terminal failure code and cancellation logic are unchanged.

A Rust test and real Studio smoke deliberately corrupt a revision in a disposable test database, show that another overdue run is still settled, and restore the document to demonstrate recovery of the degraded health state. This addresses a confirmed failure-isolation weakness; it does not claim to explain or fix the intermittent older Phase 103 separate-worker timing failure. No workflow or SQLite schema change, no dependency.

Phase 127: explicit user-created child ACP threads are supported; agent-driven delegation and parent notification are still missing. Fake ACP only, not real provider qualification.

Phase 128: one strict scalar conditional in expressions. No compound or JavaScript expressions; conditional arguments are literals only.

Phase 129: expression arguments and intermediate values are checked for credential shapes, and preview token labels are masked. Literal credentials elsewhere in stored workflow documents or execution inputs are not addressed by this change.

Phase 130: new direct workflow revisions containing credential-shaped expression tokens are refused before persistence. Other literal strings and historical documents are not retroactively scanned; raw run-input storage is unchanged.

Phase 131: private session directories are refused after canonical path resolution, including symbolic aliases and new writes below them. This does not close races with concurrent filesystem mutation or change the isolation guarantees of shell commands.

Phase 132: sandbox file access validates ownership of lexical and resolved ancestors and refuses multiply linked regular file targets even through aliases, including writes into missing descendants of foreign-owned directories. Dedicated UID is required for these ownership checks. Concurrent replacement between checking and opening remains a separate known limitation.

Phase 133: allow-listed read-only literal search returns line numbers in one bounded UTF-8 file. It runs through the existing file-tool scope and permission gates; recursive search, excerpts, regular expressions and LSP diagnostics remain unsupported.

Phase 134: one unambiguous literal file patch is available through the native agent write-tool gate. Replacement uses an exclusive temporary file in the destination directory, but the observed-content check and rename are not an atomic compare-and-swap. ACLs/extended attributes and arbitrary unified diffs are not supported.

Phase 135: cache template trigger aliases resolve in the common single-pass renderer; trigger data is not re-evaluated as an expression. The existing `get` and `get_or_pass` miss behavior remains compatible and equivalent. Historical cache rows are unchanged.

Phase 136: new cache writes check the final serialized value including fallback input; cache reads refuse credential-shaped values and resolved keys, and list/delete responses mask matching historical values, keys and key hashes. Stored historical rows are not automatically removed; the operator can delete them. Other stores and raw run inputs remain out of scope.

Phase 137: explicit operator-selected fan-out to up to eight existing ACP child threads. Each admission is independently reported; no agent-driven spawning, task decomposition, parent notification or cross-thread context sharing. Only the fake ACP harness is exercised; no real account, no automatic paid service, and existing graph ACP prohibitions remain in place.

Phase 138: file listing bounds enumeration at 1,000 entries and response at 200 accessible entries, excluding paths denied by scope or dedicated UID ownership. File reading enforces the byte bound on the opened file. Concurrent filesystem replacement remains outside this guarantee; truncated listings are partial inventories.

Phase 139: native text writes refuse observed non-regular, hard-linked and special-mode files; append validates the final bounded UTF-8 text including credential-shaped material spanning calls. Concurrent filesystem writers can still race these checks; this is neither a kernel quota nor a complete secret detector.

Phase 140: native SSH compute transfers bound the actual local read and received bytes and refuse observed non-regular, multiply linked or special-mode local files before replacing them. Loopback SSH and a scripted model only; no real GPU or paid provider. Concurrent filesystem replacement and remote filesystem isolation remain outside this guarantee.

Phase 141: shared output redactors remove credential-shaped object keys rather than leaking the key name. The marker avoids ordinary-key collisions. HTTP header redaction and native agent transcript clipping use the same protection; raw historical data and other stores are not retroactively purged.

Phase 142: explicit confirmed removal of selected ordinary linear chains in the canvas, with undo and port-preserving reconnection. Structural nodes and unsafe branch removals are refused; expression references are not rewritten. Browser tests exercise actual selection, confirmation, undo and save; the resulting graph is executed directly and in linked chat.

Phase 143: explicitly enabled native session title search is restricted to up to 500 recent chats linked to the executing workflow and its workspace. It returns at most 20 metadata matches and never message contents, with literal query semantics. No general cross-session search or ACP graph dispatch.

Phase 144: refuse cross-workspace linked workflow chats at create, update, fork and turn admission, with a second check at submission. Previously stored links are not automatically rewritten. Instance members still have instance-wide roles.

Phase 145: routine workflow links are checked against the routine's workspace on create, update, preview and execution. Historical mismatches block scheduled, manual and webhook dispatch without a run. Unpinned mode republication is unchanged.

Phase 146: the text-only SKILL.md importer accepts narrow single-quoted and uniform two-space-indented literal/folded descriptions. No arbitrary YAML, metadata, resource loading, activation or tool grants are added.

Phase 147: cache claims now use the executing run's expression scope instead of the preview fallback to other runs. Historical cache rows are not rewritten, and the editor preview remains separate.

Phase 148: runtime HTTP and web_extract preparation no longer reads outputs from the preview's fallback to other runs. Extraction settlement keeps its original prepared request. This is an expression-scope fix, not a new network or credential policy.

Phase 149: router and crew runtime prompt templates use run-local expressions, without the editor preview's historical fallback. Crew trace uses the original prepared task. The separate agent and compare preparation paths still need review.

Phase 156-R: graph agent and compare runtime templates use only their executing run; received text and pre-rendered comparison prompts are not scanned again as templates. Explicit previews retain their separate historical scope for configured templates. No previous data is rewritten.

Phase 157-R: actual data-table claims render record templates and filters using the executing run rather than historical node outputs. Editor test routes preserve their previous behavior; existing table rows are unchanged.

Phase 158-R: claimed direct LLM nodes render configured prompts in the executing run only. Prompt-path and multimodal text stays literal instead of being interpolated as instructions. No rewrite of existing documents.

Phase 159-R: implicit knowledge ingest content is data, not a template. Explicit configuration continues to render once; existing documents are unchanged. Plan-mode previews use the same distinction.

Phase 160-R: the permission-mode smoke now uses a bounded elapsed-time wait rather than 40 tight requests; terminal states and timeout remain failures. This is a test reliability correction, not a change in the permission gate itself.

Phase 161-R: an explicit node reference with a present node map cannot resolve a missing node or field from a same-named incoming data field. Standalone template callers without the map retain their historic fallback.

Phase 162-R: editor expression preview and upstream fields reject an explicit workflow/workspace mismatch and infer the saved workflow's workspace if omitted. Unsaved workflow preview stays available without history. This is context isolation, not per-workspace authorization.

Phase 163-R: `if_equal` accepts scalar input fields as comparison and result operands, with exact types and one-pass resolution. All three operands must exist and be safe, even an unchosen result; input references with sensitive key names are refused. No JavaScript, generalized expressions or compound conditions.

Phase 164-R: bounded in-memory clipboard for a connected static Set/Wait chain, same workspace only, two to sixteen nodes, 128 KiB. Paste checks capacity, creates a separate branch with fresh IDs, excludes pinned data, and is undoable as one edit. Arbitrary group copy, routing and reference remapping remain unimplemented. No new runtime, schema or dependency.

Phase 165-R: Ctrl/Cmd+D duplicates a connected static Set/Wait chain using the same validation, bounds and pin removal as Phase 164-R. It leaves both clipboards unchanged and one undo removes the added group; repeated duplicates reserve distinct IDs. This is not arbitrary group duplication, and overlapping new group positions can require manual movement. Real browser and linked workflow/chat smoke are provided; no external integration is exercised.

Phase 166-R: Shift+mouse-drag on blank canvas supports a clipped, center-based rectangle selection, with Escape and pointer cancellation, and no document mutation. The gesture uses existing group actions afterward; it is not a touch marquee or arbitrary structural edit. The previous pan and zoom behaviors are retained.

Phase 166-R gate repair — CI run 52388406585 on 70f4663d612c3beab28d2293769d21a854fac3cd failed in the Phase 55 fake-provider smoke (expected definite HTTP 402 refusal, observed unconfirmed with the janitor's stopped-server diagnostic). Code inspection confirmed an admission/claim gap and stale sweep snapshots. Register the driver under the approval store lock, keep accepted approval alive independently of the response, and recheck the current state under that same lock before recovery. Added deterministic Rust fixture and strengthened registered fake-provider smoke; new candidate not yet tested. The unconfirmed reservation and owner reconciliation remain intact. This is not real GPU validation or multi-process coordination.

Phase 167-R: the common new-workflow-revision gate rejects long provider-key-shaped `sk-` literals in strings and object keys, including direct Set fields and direct model prompts. Short examples and authorization documentation remain acceptable under this narrow gate. Matching is heuristic, not exhaustive: other formats, historical revisions, encoded/split credentials and raw run-input storage are unchanged. The parity matrix now limits the no-secret-storage claim to configured credential values.

Phase 168-R: all canvas copy paths keep static configuration without observed pins, and refuse long provider-key-shaped literals within a 128 KiB node clipboard bound. Accessed legacy clipboard data is cleaned or discarded before paste. The original pinned node remains unchanged and single-node cross-workflow browser clipboard use is preserved. This is not a general browser-storage purge or a universal credential detector.

### Phase 169-R — Preserve operator DLQ decisions during replay settlement

Successful replay settlement now conditionally updates only an existing non-dismissed entry. A later operator dismissal (including its timestamp) or deletion remains authoritative, while the successful run itself still returns success. The SQLite update is conditional at write time, including when another process operates on the same database. This is not cancellation, replay deduplication or durable settlement after restart. Unit coverage exercises normal settlement, dismissal and deletion; a real-server smoke gates a replay using a local HTTP stand-in and exercises the concurrent operator actions through the existing APIs. No schema, dependency or migration.

### Phase 170-R — Atomic skill rollback

The shared rollback path used by the operator API and agent tool reads the selected version, updates validated skill content while preserving current activation in SQL, and records and reads the new version inside a single write transaction. A rejected history insert therefore leaves both skill content and history unchanged. Unit and real-server regression coverage inject a failed history write before allowing a successful restore, check the disabled state and verify the exact history snapshot after restart. Other skill create/edit and standalone snapshot paths are not changed by this phase. No schema, dependency or migration.

### Phase 171-R — Atomic recorded skill creates and edits

The Studio create and legacy full PUT APIs, content editor, portable import and agent skill create/update use write-transaction helpers to persist validated content and history together. The standalone snapshot reads its source and resulting record within its write transaction. Agent edits preserve activation at write time; the legacy full PUT still explicitly sets its enabled field and the content-only editor still preserves activation. Low-level unrecorded registry calls remain available to internal callers. Unit coverage injects denied history writes in the agent tool path; a real-server smoke exercises failed create, failed full and content-only edits, successful retries and exact persisted snapshots after restart. No schema, dependency or migration.
