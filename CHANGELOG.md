# Changelog

All notable changes to Reddington. The crate version is still `0.1.0`: nothing
below has been released or tagged. Cutting a release and tagging it need the
owner's approval (see `AGENTS.md`).

## Phase 260 — Diagnose and recover an execution

Canvas history and workflow Chat share a run diagnostic. It shows the saved revision, origin and status, and distinguishes opening the timeline, observing or resuming a wait, cancelling, and requesting a replay. A replay reuses the saved revision and input for an eligible local workflow and deduplicates retried requests by intent.

## Phase 258 — Bind message actions to the saved conversation

While a reply is in progress, the open conversation hides Undo, Edit and Ask again. The controls return on saved messages when the reply closes.

## Phase 257 — Sample server resources and download diagnostics

System Health shows server CPU time and resident memory. Owners can save a versioned snapshot of aggregate runtime, queue and database measurements.

## Phase 256 — Query JSON in mapped expressions

The shared expression picker offers a bounded JMESPath helper for JSON fields, indices, projections and filters. The preview and the workflows launched from Canvas or Chat use the same evaluator.

## Phase 255 — Save workspace security reports

Owners can generate a passive configuration report from System Health and compare the saved results. The report covers configured ingress, credential references, HTTP actions, native table changes and ingestion from the File Vault.

## Phase 254 — Share a thread with an approved search workflow

A Studio owner can let a saved workflow revision search a specific thread in its workspace. The Agent needs the shared-session search tool in that revision and a loopback model route. The owner can revoke access from the same dialog.

## Phase 253 — Protect conversation exports

Conversation exports check recognizable credentials and known sensitive literals from the thread's workspace. The Chat menu can download one session as JSONL, preserving its text, metadata and references. Markdown exports include the saved thread purpose.

## Phase 252 — Give chat threads a saved purpose

The first message supplies a short title and purpose when the thread has no manual value. Edit or clear the purpose from the Studio menu. The existing local title suggestion remains optional and preserves a rename made while it was waiting.

## Phase 251 — Describe and collapse canvas groups

Canvas groups can save a description and collapse into a header. Connections to the surrounding workflow remain visible. Expanding or undoing restores the original view and leaves execution unchanged.

## Phase 250 — Replay local template loops from history

Bulk replay accepts failed runs with a bounded sequential template loop and compatible local steps. At confirmation it checks the source run for pending, uncertain or confirmed external effects. The action uses the saved workflow revision and keeps its existing workspace and retry protections.

## Phase 247 — Search earlier messages in the run's workflow chat

An Agent can search earlier messages in the workflow conversation that started its run. The Studio records the conversation and its originating user message during admission. Runs without that record keep their existing title search.

## Phase 245 — Partial execution through named join inputs

Canvas and workflow Chat can reuse compatible scalar join inputs, preserve skipped branches and recalculate a join when its data or input order changes.

## Phase 244 — Persistent form deadlines and local callback acknowledgements

Human Input can cancel or continue when its response deadline expires. Approval forms cancel on expiry. An operator can configure a fixed JSON acknowledgement for a local one-time Wait callback.

## Phase 242 — Partial execution through saved scalar routes

Partial execution can restore compatible Condition and Switch outputs and their selected branch. The preview refuses branches excluded by a restored decision and recalculates a route when its execution configuration changes.

## Phase 241 — Published form pages and time-of-day fields

A published form can group its fields into pages and admit the workflow on the final submission. The server validates all declared fields on admission. Published forms and the Studio's in-run forms can collect a time of day.

## Phase 240 — Saved execution filters and history operations

The Studio can save private history filters and prepare owner-approved removal or replay over an exact set of runs. Each confirmed batch records progress in SQLite so an interrupted request can resume without repeating an admission.

## Phase 239 — Absolute and bounded waits

Wait nodes can use a UTC instant or limit how long an editor or local webhook signal is accepted. Timeout and callback admission share the existing durable timer, and the result records what resumed the run.

## Phase 238 — Reuse compatible inputs for partial runs

Canvas and workflow Chat inspect retained inputs before executing a selected step. The runtime restores compatible pure prerequisites while recording which steps ran and applying the selected step's normal authorization.

## Phase 237 — Workflow drafts and explicit trigger publication

The Studio saves private drafts in SQLite and can reopen them after restart. Publishing triggers pins the selected saved workflow revision, and unpublishing suspends new trigger admissions.

## Phase 236 — One-time local Wait webhook

An authenticated operator can provision a callback for a signal wait in Canvas or workflow Chat. The server stores a credential verifier and consumes the grant in the same transaction that resumes the wait.

## Unreleased — `consolidate/v0.1-editor`

Workflows use schema-32 (28 Studio node kinds); documents written for an
earlier schema stay valid and run unchanged. SQLite `user_version` is 72.
Each phase landed as one pull request with its own smoke test in
`.github/workflows/phase-0.yml`.

### Schedule moving calendar dates and bounded years (Phase 235)

- Cron supports a seventh field for the year and `L`, `W`, `#` and `?` in the calendar fields. The existing zone rules apply, and the last time of a bounded schedule stays consumed.

### Record and find execution metadata (Phase 234)

- The shared run annotation editor stores searchable metadata and an optional estimate of manual duration. A successful run shows estimated savings using its measured elapsed time. The baseline remains visible as an estimate.
- Workflow revisions can set a default manual duration and capture selected results from completed nodes when a run ends. The result and its provenance stay with the run through restart.

### Query two lists within each workflow item (Phase 233)

- The Transform node can join two lists with one read-only SQL query over a private in-memory database. Each row exposes its position and JSON value. This operation shares the Canvas and workflow Chat execution path and keeps item links.

### Map prior node output from the inspector input pane (Phase 232)

- Search the Schema and Table views for saved upstream outputs, then drag a reference into a mapping field or click to insert it. The JSON view shows the same bounded previews. Protected values stay masked.

### Accept compound durations and calendar phrases (Phase 230)

- Workflow triggers and routines accept durations such as `1h30m`, recurrence phrases such as `weekdays at 9am`, and one-shot aliases such as `in 90m`. A change to an equivalent one-shot spelling preserves the deadline and its execution receipt.

### Pin a node version in an immutable workflow revision (Phase 229)

- The node inspector and workflow API can pin a supported node version. Wait version 1 keeps a deadline, while version 2 also accepts an editor-only resume without a deadline. Old documents retain the behavior selected by their saved fields.

### Map exact scalar, date, list and boolean arguments (Phase 228)

- Selected helpers can read their arguments from input fields, including the exact key used by Pluck. Boolean helpers require JSON booleans. Studio preview, workflow Chat and Canvas evaluate the same bounded expressions.

### Preserve workflow items across a durable wait (Phase 227)

- Timed waits and waits resumed by an editor preserve item lineage and the settings in the running revision across restarts. The editor's resume body is attached to each item. An oversized result leaves the wait pending.

### Keep a workflow waiting until an editor resumes it (Phase 226)

- The Wait editor can save a wait without a deadline. Its state survives a restart, and the existing editor-only resume route settles it once. Workflow Chat returns the linked run when it is waiting for an editor, including on the streaming path.

### Merge two lists within each workflow item (Phase 225)

- The Merge Lists transform can read both lists from the current item and preserve its origin link. Matching uses exact composite keys and keeps the order of both inputs. Result limits are checked as rows are added.

### Bound mapped expression operands (Phase 224)

- Replace, Split and Join can read exact string arguments from mapped input fields. Numeric, text and conditional arguments reject sensitive field names before accessing them. Signed integer division refuses zero and overflow before considering a fractional result.

### Preserve mutating item batch receipts across recovery (Phase 223)

- Replay of an interrupted HTTP item batch requires reconciliation when the source has a confirmed or indeterminate effect. A batch with only proven unsent operations can replay. The recovery check restarts a worker while a local peer holds its second request.

### Route empty item results in the Switch editor (Phase 222)

- The item editor exposes two Switch output modes. With zero produced items, one empty result can go to the first port with links to the received items. Older revisions keep their saved default-port behavior.
- A Switch with Route error branch accepts a connection to its error output alongside the named success routes.

### Retain Execute Once on compatible Switch imports (Phase 220)

- A compatible first-match Switch import retains Execute Once in the saved Plan. The converter keeps emitting review notes for routing options whose behavior cannot be preserved.

### Bound mutating HTTP batches by item (Phase 219)

- An explicitly configured HTTP item batch sends requests in input order under one timeout budget. Each request goes through authorization, workspace and lease checks and has its own receipt position. A failure after an admitted effect stops for reconciliation before another attempt.

### Deactivate actions in item workflows (Phase 218)

- A deactivated item action passes on every input and its origin link. The runtime handles deactivation before approving or dispatching an action, so a disabled HTTP step creates no request or receipt.

### Named Switch routes for workflow items (Phase 217)

- Switch applies the first matching rule independently to each item and preserves its origin link. Execute Once selects a single input. Always Output Data sends an unpaired empty item to the configured fallback.

### Recovery checks for a mutating HTTP item (Phase 216)

- Qualified explicit cancellation, restart after a dispatch, an acknowledged response that exceeds the local output limit, and a run deadline shorter than the HTTP request timeout. The local HTTP peer observed one dispatch in each case.

### Local transforms with item settings (Phase 215)

- Pick, Rename, Filter Array, Sort, Limit, Dedupe, Summarize and Split Out now process each workflow item with its origin link and the existing output cap. Execute Once and Always Output Data use the same settings in Canvas and workflow Chat.
- An empty item batch can reach a mutating HTTP step without asking for approval for a request it cannot send. A single empty object is still an input and requires approval in Auto mode.

### HTTP receipts for the first item (Phase 214)

- A mutating HTTP node with Execute Once can dispatch the first item using the existing approval and receipt path. The worker settles the transport outcome before deciding the step result. An indeterminate outcome stops for reconciliation, even when a node has an error policy and retries configured.

### Bounded HTTP read batches (Phase 212)

- A GET node can read workflow items in order under one timeout budget. It checks the worker lease before each request, includes lineage in a running output size limit and reuses the worker's run cancellation. Execute Once still limits the read to the first item.

### HTTP reads on the first workflow item (Phase 211)

- A GET node with Execute Once can read the first item and preserve its lineage. An empty batch settles without a network request. The compatible n8n import retains the item switches in Plan.

### Item settings on expanded templates (Phase 210)

- Template transforms can evaluate the current workflow item and keep its source links. A compatible expanded n8n Set keeps Execute Once on the first action and Always Output Data on the last, including when the converted graph contains an error collector.

### Error routing for expanded imports (Phase 209)

- A directly translated Set chain routes a failed stage to the original error output using the first produced input of a Join. The recovery branch receives the failed payload. Successful chains skip the recovery branch.

### Item settings in imported plans (Phase 208)

- A directly mapped n8n item graph carries Execute Once and Always Output Data into its saved Plan. Preview the graph without admitting a run, then publish a revision with execution permissions when ready. Unadapted graphs retain their legacy conversion and flag-specific review notes.

### Item-mode node settings (Phase 207)

- Set Execute Once and Always Output Data in the node editor. The shared runtime preserves the first input link and emits an unpaired empty item when requested. Item workflows can continue or route a sanitized error after retries. Direct n8n error branches retain their port when converted.

### Item lineage (Phase 206)

- Enable item mode per workflow to preserve paired links through conditions, joins, batches, Code and local loops. Canvas Replay shows links to contributing nodes and ports. Existing workflows keep the same payload contract.

### Workflow static data (Phase 205)

- Enable a small workflow-wide or node-specific state object in a Python Code node. Live schedules and webhooks commit it with the successful run. Concurrent writers detect stale state, and previews use a disposable state object.

### Named agent toolsets (Phase 204)

- Save and manage named sets of native tools within a workspace. The node editor and profile setup copy the selected set into the existing allow-list. Editing or deleting a preset leaves previously saved profiles and workflow revisions as they were.

### Inspect effect receipts from Canvas and Chat (Phase 203)

- Instance owners can inspect the HTTP and MCP operation receipts in the existing Canvas replay panel or in a workflow Chat response. The view loads metadata on demand and stays in the selected workspace.

### Durable receipts for mutating HTTP requests (Phase 202)

- HTTP nodes record each POST, PUT, PATCH and DELETE dispatch under the worker lease. This also covers each page of a paginated POST. An unconfirmed result stops the workflow for reconciliation. GET keeps its existing retry behavior.

### Durable MCP receipts for agents and workflows (Phase 201)

- The native Agent and MCP Tool nodes record authorized `tools/call` dispatches before contacting the connector. An uncertain result stops the workflow for reconciliation. A recovered agent step checks the receipt before asking its model for another turn. The operation identifies the connector and tool without retaining the request or response.

### Bounded native context (Phase 200)

- Direct Chat sends the current message in full and retains recent complete history within a byte budget. The Agent node sends the original task and recent tool receipts in its follow-up requests. Both mark omitted history in model context. If a write or execution receipt is compressed, the agent retains its outcome and requires operator reconciliation before another effect in that attempt.

### Workflow favorites (Phase 199)

- Mark saved workflows in Explorer. Favorites rise to the top of the canvas library and the Chat workflow picker. Use **Favorites only** in Explorer to filter the active workspace.

### Agent tool presets (Phase 198)

- Choose a calculator, an attempt checklist, or no tools when creating an agent profile or editing an Agent node. A node can inherit its profile's tools or keep an explicit empty list. Linked workflow chat uses the same saved binding.

### RSS and Atom feed reading (Phase 197)

- Web Extract reads bounded RSS or Atom feeds from a URL or inline XML and returns entries with titles, links, IDs, and dates. The agent's `web_fetch` tool accepts the same feed mode and uses the existing outbound guard.

### Workflow sticky notes (Phase 195)

- Sticky notes offer eight colors and an optional Markdown preview. Use the same note editor on Canvas or open Workflow Sticky Notes from Chat's command palette. Existing notes still load as plain text.

### SQLite filesystem capacity (Phase 194)

- Doctor and the Studio self-check report the available space on the SQLite filesystem on Unix. Less than 64 MiB raises a warning. The diagnostic can be opened from Canvas and Chat and the report omits the filesystem path.

### Run annotations (Phase 192)

- Rate, tag and leave a note on a saved execution from Run History or a linked workflow chat reply. Run History filters by rating and exact tag, including a tag named `all`. The API preserves fields omitted from an update. Workflow schema and SQLite `user_version` stay unchanged.

### Isolate run-time watchdog failures (Phase 126)

- A damaged workflow revision or failed settlement no longer aborts the remaining checks in a watchdog sweep. The current incomplete-check count degrades System Health, with a cumulative counter and bounded sanitized logging; a later clean pass clears the current issue. Existing time ceilings, terminal transaction, and cancellation semantics unchanged. No schema or dependency change.

### Cumulative ACP protocol-time allowance (Phase 125)

- Optional operator setting `REDDINGTON_HARNESS_THREAD_SECONDS` (10–604800, off by default) limits the sum of reserved protocol seconds for a chat thread across logins and restarts. Every known ACP turn reserves its configured maximum, or the remaining allowance if at least ten seconds, within the message/receipt/queue-transfer write. The grant is the harness's actual protocol timeout and also reduces its CPU-time parameter. No refunds, even on failure, and no automatic retry. UI reports reserved seconds and the next grant; no measured token/cost or whole-sandbox runtime claim. SQLite user_version 72.

### Durable inert ACP waiting prompt drafts (Phase 124)

- Bounded SQLite recovery drafts retain waiting text/order and original actor plus a provider configuration fingerprint, but no login token. After restart a current editor/owner login for the original actor must explicitly requeue the draft at the live tail; owners may discard but not execute another actor's draft. Consumption, user message and receipt commit together. No automatic replay; SQLite user_version 71.

### Fence ACP waiting prompts to their original provider (Phase 123)
- The process-local FIFO retains the exact non-secret provider registry snapshot, including revision, creation identity, model classification and locality. Before admission it refuses a changed/removed/recreated provider or permission mode without inserting a user message; later explicitly enqueued prompts with the new configuration may proceed in order. No automatic retry, no credential values, schema or dependency change.

### Reviewed ACP context compaction (Phase 122)
- An idle ACP thread may apply a reviewed context summary (manually written or drafted by an explicitly chosen enabled local zero-configured-cost model). Preview is non-mutating and bounded; application fences the latest message and transactionally discards the native resume ID while preserving the transcript, sandbox and Git project. Next fresh session receives the summary plus newer message context. SQLite user_version 70. No native context mutation, live turn steering, cloud fallback or automatic compaction.

### ACP negotiation and write deadlines (Phase 121)
- The operator-defined ACP turn duration also bounds process negotiation, and every protocol write is limited by the remaining deadline and a two-second write cap. Cancellation has its existing two-second grace, with bounded writes. A partial/failed frame poisons the transport and clears the ambiguous resume ID; a real receipt reports failure and the thread can start a new turn. No change to Hermes's separate ACP path, schema, dependencies or isolation gates.

### Bounded terminal ACP event metadata (Phase 120)
- Persist a safe projection of the available live event suffix atomically with the terminal ACP receipt and its reply, when present. Only event sequence/type and boolean session/permission outcomes are retained; no event text, IDs, permission options, thought text or native snapshots. Chat can inspect archived metadata after restart. At most 1024 windows, 128 events per window; eviction does not affect receipts or replies. No live-crash archive or process continuation. SQLite user_version 69.

### Edit and reorder ACP prompts before admission (Phase 119)
- Waiting prompt text can be edited only by the original actor with retained authority. Owners can reorder waiting items; editors can reorder adjacent items of their own. Starting items are fenced. The chat exposes edit/move controls only where permitted. No steering, durable queue, migration or dependency change.

### Explicit FIFO of ACP follow-up prompts (Phase 118)
- When a background ACP turn is active, queue bounded text prompts for ordinary detached admission in FIFO order. Pending entries block overtaking and thread/sandbox changes; cancellation and original-login revocation are enforced. Queue state is process-local; the actual turn receipt is durable. No automatic retry, restart replay, reorder/edit, steering, schema or dependency change.

### Bounded active ACP event replay (Phase 117)
- Reconnecting Studio clients can read a sequenced, bounded in-memory suffix of scrubbed live ACP events for the matching background turn. Gaps are visible; the final persisted transcript remains authoritative. No disk event journal, no replay after settlement or restart, and no schema or dependency change.

### Detached ACP turns (Phase 116)
- Optional `background: true` on enabled ACP streaming chat; browser disconnect no longer stops that opted-in turn. The original login authority, explicit cancellation, permission cards and durable receipt remain in force. The chat polls status and loads the final stored reply after reconnecting. No event replay, prompt queue or restart continuation; no schema or dependency change.

### Durable ACP turn receipts (Phase 115)
- Record actual streaming ACP admission with the user message, and terminal state with the scrubbed reply; fence one running receipt per thread. A per-database Studio authority lock fences startup recovery (workers are unaffected). Startup marks interrupted attempts and resets their ambiguous resume identifiers, without replaying. Chat deletion cascades receipts. Harness state shows the last receipt and flags interrupted turns. SQLite user_version 68; no detached execution or event replay yet.

### Reserve ACP turns before admitting messages (Phase 114)
- A harness turn reserves its thread before the user row is inserted, with a snapshot of its ACP provider. Concurrent sends and mutations receive 409 while the turn is active; chat sandbox maintenance shares the reservation. The caller's audit context is preserved, and the turn releases after reply persistence rather than waiting for SSE delivery. No durable queue or background-turn semantics, workflow schema, SQLite or dependency change.

### Phase 113 — Independent Git projects for ACP threads

- Optional operator-only local Git bundle and exact commit; an independent local repository per isolated ACP thread, with cancellation, no automatic overwrite, and reset invalidation of the ACP session. Git installed in Docker. Real local Git and a stand-in ACP peer are the test target; no remote repository, real harness, paid provider, or shared worktree. SQLite `user_version` 67; no workflow schema change.

### Attempt-local agent task list (Phase 112)
- Native allow-listed `todo_list` and `todo_write` tools read or atomically replace a bounded, attempt-local list. Task states are agent-reported, never execution receipts. Invalid replacements preserve the earlier list; separate runs, retries and workflow chat turns start empty. No external side effects, schema or dependency change.

### Honest termination of agent tool loops (Phase 111)
- A loop that reaches its tool/time limit or loses the model after a tool call no longer returns a canned successful completion. It settles the step as stopped (no automatic retry, since tools may have side effects), retaining run-budget failure codes and the attempted tool history where trace storage succeeds. A linked workflow chat reports the failed run. Configured error routes remain available.

### Portable SKILL.md interchange (Phase 110)
- The Studio can preview and import a text-only SKILL.md with portable name and description scalar fields, and export the same subset. Imports are new disabled skills with no tools, tags or routing preference; creation and history are atomic. Unsupported front matter is rejected and duplicate identities never overwrite. Export omits Reddington-specific metadata. Editing through the Studio now preserves activation and records the edit atomically. No new dependency or migration.

### Drag expression mapping tokens into node fields (Phase 109)
- The existing Map Data picker now allows real drag-and-drop of upstream, variable, input and clock tokens onto visible supported fields; a same-field drop replaces the saved selection, a different-field drop appends. Click mapping and function controls remain available. Only picker-originated tokens for the current editor context are accepted, not preview values or external custom drags. Whole-node catalog previews use the existing secret-shaped value mask. No runtime, schema or dependency change.

### Date differences on an explicit calendar (Phase 108)
- `date_diff` counts whole calendar months and years on the supplied named zone, including changes of UTC offset, using the same calendar movement as `date_add`. No zone and fixed offsets keep their previous semantics; seconds through weeks remain elapsed durations. The editor exposes the zone for date differences, and the converter retains a known n8n workflow zone for calendar differences only. No schema, migration or dependency change.

### Bounded evaluation regex dialects (Phase 107)
- Existing regex assertions keep the legacy grammar; `regex_dialect: "grouped"` opts into grouping, alternation and quantified groups. Both now use a bounded non-backtracking state-set matcher. Unsupported grouped syntax is rejected on save, and input/work limits report evaluation incomplete rather than a false nonmatch. No dependency or SQLite schema change.

### Record explicit skill activation changes (Phase 106)
- Enable and disable commit the new state and an attributed version in one SQLite transaction. Repeating the same state does not change its timestamp or history, and a history-write failure rolls back the toggle. Rollback restores instructions only, never activation. Existing history is not reconstructed. No schema, dependency or layout change.

### Use a numeric input field as an expression operand (Phase 105)
- Binary arithmetic (plus, minus, times, divided_by, modulo) accepts an unquoted `input.path` second operand, including nested fields and list indexes. It must resolve to a finite JSON number; missing, wrong-type, invalid and zero-divisor cases stay unresolved. Existing quoted literals keep their meaning, no JavaScript or recursive rendering, no schema or dependency change. The picker describes the supported operand, and linked workflow chat uses the same renderer.

### Resolve actual agent profile routing defaults (Phase 99)
- The profile resolve endpoint now uses the same selector as a workflow agent, returning a configuration-only resolution (primary/fallback, tier, locality, permission, and configuration issues), while preserving the existing top-level profile fields. Missing/disabled routes are reported and ACP is identified as unsupported for workflow-agent dispatch. No model, harness or network call is made. The shared Agents explorer offers Check route on persisted profiles in Canvas and Chat. No schema or dependency change.

### Refuse mismatched permissions on pinned routines (Phase 98)
- A non-plan routine pinned to a revision whose workflow-level permission differs from the routine's mode now records a blocked history entry and refuses admission with 409, without running or republishing the workflow. Matching and plan-only routines continue as before. Unpinned routines still use the historic republish path; node-specific modes are unchanged. No schema change.

### Import a calculator-equipped n8n AI Agent (Phase 97)
- An enabled Calculator attached via `ai_tool` to the recognized n8n AI Agent becomes one native `agent` node with only `calculator` allow-listed, retaining the prompt, provider selection and `output` field. Other tools and memory are reported but not enabled; without the recognized calculator the Phase 84 LLM mapping remains. Imports stay in plan mode. No schema or dependency change.

### Native bounded arithmetic for agents (Phase 96)
- An opt-in `calculator` tool on the existing agent allow-list evaluates a small decimal arithmetic grammar (+, -, *, /, %, unary signs and parentheses), refusing executable syntax, nonfinite results, zero divisors, overlength and deep nesting. No filesystem or network access. The result is explicitly binary64, not exact decimal accounting. Canvas agent and chat linked to that workflow share the same implementation; direct-model chat does not gain a tool loop. No schema or dependency change.

### Fence uncertain GPU rental creation (Phase 95)
- A lost, ambiguous or unusable creation answer now leaves the rental `unconfirmed`, including after restart, with the approved reserve (or greater elapsed estimate) charged against the provider budget; further rent/edit/delete operations are blocked. No create retry. Owner console attestation may mark it `reconciled`, separately from confirmed destruction, retaining the estimate and operator/time. The existing explicit refusal path remains failed at zero. SQLite migration 66 preserves earlier rows, whose historical failed records are not reclassified. No vendor account was used.

### Select and move multiple canvas nodes (Phase 94)
- Shift/Ctrl/Cmd-click toggles membership; Select All Nodes and Ctrl/Cmd+A (canvas focus) select the whole graph. Drag or Alt-arrow moves selected nodes with one shared delta, preserving spacing; each drag is one undo operation. Escape returns to the primary node. Inspector and individual node operations remain single-node; group copy/delete and rectangular selection are not implemented. Selection is not persisted and no schema changes.

### Keep inline media extraction previews out of the vault (Phase 93)
- Inline media tests now use the same bounded extraction and redaction without saving a file or ingesting knowledge. Inline results are marked `preview_only`, with no reusable file id, attachment or image URL. Image preview metadata still requires a recognized MIME-matching header. Existing file-id tests, explicit uploads and workflow media execution remain unchanged.
- Inline extraction runs off the shared store lock with at most two simultaneous previews. Excess calls are refused rather than queued. No schema change.
- Browser qualification exposed a late Audit response overwriting Checkpoints. Audit now paints only its active tab and latest request; the browser audit deliberately delays the response across the tab switch.

### Roll back cache and table inspector previews (Phase 92)
- Cache and data-table node test routes now use a real SQL-only transaction, rolled back after computing the result (including on failure). No rows, cache invalidations, hit counts, expiry purges or auto-created tables persist from a preview. The response reports `test_mode: preview`; explicit `apply: true` retains the legacy live behavior. The inspector always asks for a preview. Workflows, CLI and direct table/cache operations remain unchanged. Media uploads are outside the SQL-only preview scope.

### Distinguish credential configuration checks from authentication (Phase 91)
- The existing credential test route explicitly reports `check_scope: configuration_only` and `remote_verified: false`. Its legacy `ready` and `ok` flags still mean environment values are present. The Studio action is labelled Check configuration and displays a warning for blocked base URLs. No remote authentication request is made, and no secret value is returned.

### Use live sources in research templates (Phase 90)
- Newly instantiated Web Research & Digest Agent and Web Research → Data Table CRM templates fetch the supplied `input.url` and call the configured model router instead of embedding fixed HTML or pinning a canned reply. Knowledge ingestion and CRM writes use actual fetched results; in-app alerts remain previews. Existing saved workflows are unchanged. No schema or dependency change.

### Rehearse package table definitions before importing (Phase 89)
- Package dry-run and apply share a table creation plan using the same definition validation as the direct table API. Reject malformed lists, invalid names/descriptions/columns, duplicate table names and cumulative capacity overflow before writing any bundle workflow. Existing tables retain their columns and rows. This is prevalidation, not a single atomic transaction across all package data. No schema change.

### Check image headers before preparing vision input (Phase 88)
- File Vault reports `vision_ready` only for recognized positive-dimension raster headers matching their MIME, with `image_validation: header_only`. Older unverified metadata is labelled as such. This is not full decoding or a provider capability test.
- The media node rejects unsupported/mismatched headers in Vision Payload mode; only recognized headers produce vision blocks. Direct chat and workflow model attachment preparation omit unrecognized images and include an explicit notice. The existing editor badges distinguish checked from unverified headers. No schema change.

### Report actual routine memory effects (Phase 87)
- Routine history distinguishes executed memory reads/searches from confirmed writes/deletions using the pinned workflow revision and its actual completed steps. It no longer interprets arbitrary leaf payload fields as proof of a mutation. Planned, pinned, disabled and restored steps do not count; no schema change.
- Review H-P1: the authenticated v2 MCP preview is intentionally a fixture, as specified by ADR 0006; general connector calls belong to `mcp_tool`. No change to the legacy gate.

### Continue a stopped workflow checkpoint (Phase 86)
- In a single active linear workflow, execute up to a checkpoint node and continue the remaining nodes from its original revision. The verified prefix's outputs are restored atomically and marked not run/restored, without repeating side effects. New gates and permissions still apply; each checkpoint admits at most one continuation.
- Teleport now explicitly prepares handoff metadata; requesting its former `resume: true` is refused rather than silently restarting from the root. The resume action in the shared Checkpoints explorer continues a verified local workflow, not a harness, provider switch or portable session.
- Branched, completed, imported, forged, or budget-limited sources are refused; direct and DLQ replay of a continuation are also refused to avoid rerunning restored side effects. No schema or SQLite migration.

### Workflow preflight refuses ACP providers (Phase 85)
- The workflow preflight marks an enabled ACP provider referenced by an active workflow node as a failure, not as a callable model. Disabled providers still fail and disabled nodes remain excluded. Direct chat harnesses are unchanged.
- Preflight also checks the default and rule providers of routers inside loop nodes. No provider is contacted; no schema or database change.

### n8n AI nodes are converted (Phase 84)
- The n8n converter turns an AI Agent, a Basic LLM Chain and OpenAI's "message a model" node into an `llm` node: prompt, system message (at the start of the prompt) and the field n8n wrote the reply to (`output`, `text`, `content`). Before, every AI node was a placeholder.
- The model, tool and memory nodes n8n connects under an AI node are read with it and no longer arrive as loose steps; the report lists them under `attached`. The model's name picks a provider here that serves the same model; otherwise the built-in `llama-local` stands in and the report says so. Tools and memory are reported, not carried over.
- A provider for all AI nodes can be chosen: the select in **Explorer → Integrations → Convert an n8n workflow**, or `model_provider_id` in `POST /api/integrations/n8n/convert`.
- Other AI nodes stay placeholders. Converter only: no runtime, schema or SQLite change.

### A keep time for run data (Phase 100)
- `REDDINGTON_RETAIN_RUN_DAYS` (1 to 3650, off by default): that many days after a run ended, its input, the outputs and failures of its steps and the copies other tables kept of them are removed, on the janitor's timer. Until now they were kept for ever.
- The run stays listed with its state, times, steps, token counts and cost, carries a `run.expired` event and `expired_ms` in `GET /api/runs/{id}`, and is shown as `data removed` in the Studio. Budgets and analytics do not change.
- A replay of such a run, and a request that reuses its idempotency key, are refused with 409 and the reason. Runs that have not ended are never touched.
- `protection.retention` in `/api/system/health` and the audit entry of a retention pass gain `run_days`.
- No schema or SQLite change. Phases from 100 on are a second line of work running beside Phases 85 and later.

### Import cURL in the HTTP node (Phase 101)
- The parameters of an HTTP node have an **Import cURL** block: a pasted `curl` command (from an API's documentation or a browser's "Copy as cURL (bash)") fills method, address, headers, query, body and time limit.
- A credential in the command is never imported: `Authorization`, cookies, `-u`, a user and password in the address, key-like headers and query fields are left out and named, never repeated, and the block says which Credential Profile or env var takes their place.
- `POST /api/integrations/curl/import` (`{"command": "..."}`) answers with the binding and what was left out; it stores nothing and needs the editor role.
- An option the reader does not know is refused by name; HEAD, multipart forms (`-F`), files (`@file`) and Windows `cmd` quoting are not imported.
- No schema or SQLite change.

### The published completions route streams the answer as it is written (Phase 102)
- `stream: true` on `POST /v1/chat/completions` sends the text of a published workflow while its model writes it, when the workflow ends in one `llm` node that writes `reply`. Before, the whole answer came in one frame when the run ended.
- Only whole words are sent, redacted as the stored answer is: a key the model writes never leaves in pieces. When the run ends the stored answer decides; the stream ends with `stop` only if what was sent is how that answer reads, and with the error `answer_changed` otherwise (a second attempt of the node that said something else).
- Every other workflow (a node after the model node, another output field, an output schema, a condition, a switch, an error branch) answers in one frame at the end, as before.
- **Behaviour change:** a stream used to give up 20 seconds after the request; it now gives up after 20 seconds without text, so a long answer is no longer cut off. The answer without `stream` is unchanged.
- Works with a separate worker process too. No schema or SQLite change.

### A workflow fetched from an address (Phase 165)
- `POST /api/workflows/fetch-url` with `{"url": ...}` downloads a workflow document and hands it back as a bundle; nothing is written. Importing it is the existing `POST /api/workflows/import`, after reading it.
- It takes what a workflow is shared as: an export bundle, `{"workflow": ...}` or the bare document, served as JSON or as text. An n8n export is refused with where to convert it.
- The download is one GET through the HTTP helper: no credential or cookie is sent, hosts on this machine or a private network are refused unless `REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT=1` (also at every redirect), and an answer over 256 KiB is refused.
- A refusal says what the answer was not and does not repeat it.
- In the Studio: an address field and **Fetch from address** in the "Run input and workflow JSON" dialog (and "Import Workflow from Address" in the command palette). The document is written into the JSON field to read; **Import this bundle** imports it.
- Changed: an OpenAPI or Postman spec fetched by address that is larger than 1 MiB and served as text used to be read cut off; it is now refused, as one served as JSON already was.
- No workflow schema or SQLite change.

### An agent that goes round in circles (Phase 191)

- An agent whose last two tool calls repeated earlier ones, with the same arguments and the same results, is told so with the results. After four in a row the step ends as failed, in place of going on to the iteration limit.
- Calls that wait are not counted: the ones that look at a compute host, and any that took five seconds or more.
- No setting, workflow schema or SQLite change.

### Commands an agent may not run (Phase 190)

- `shell_run` and `compute_run` refuse a command that would delete the whole machine, a system folder or a home folder, erase or write over a disk, turn the machine off, end every process or start copies of itself without end. No permission mode lifts it, `full_access` included, and there is no setting for it.
- The model is told why, and the run goes on. The trace shows the call as one that did not run.
- It is for mistakes and not a sandbox: a script, a variable or an encoded command gets past it.
- No workflow schema or SQLite change.

### An earlier message of a thread, edited (Phase 189)

- **Edit**, on a message of the person that is not the last one, puts it back in the message box and takes it and all that came after it out of the thread, once confirmed.
- `POST /api/chat/sessions/{id}/undo` takes `through`, the id of the thread's last message as the caller sees it. With it, any message of the user may be named; if the thread has gone on since, nothing is taken out (409).
- No workflow schema or SQLite change.

### A persona for new chat threads (Phase 188)

- `GET` and `PUT /api/chat/default-persona`: the persona the new threads of a workspace begin with. **Use for new threads** in the persona dialog sets it to the text shown there, or takes it away when there is none.
- A thread created without `system_prompt` gets it. One created with an empty `system_prompt` has none, as before.
- New SQLite table `chat_default_personas`; `user_version` stays 72. No workflow schema change.

### A prompt of the library put into a chat message (Phase 187)

- A slash and some letters in a chat thread's message box list the prompts of the workspace's library by name. The one chosen, with the keys or the mouse, takes the place of what was typed, and its first `{{name}}` is selected to be written over.
- No new endpoint, workflow schema or SQLite change.

### The last message of a thread, taken back or asked again (Phase 186)

- `POST /api/chat/sessions/{id}/undo` takes the thread's last message of the user and its answer out of the thread, and gives the message back. The body names the message, so a thread that went on since is left alone (409).
- **Undo** and **Ask again**, on that message: the first puts it back in the box, the second sends it again.
- Refused (409) while an answer is under way, and for a message a harness was told, which the harness would still remember.
- Both hold to the thread and the workspace they were pressed in. With another one open by the time the server answers, or something else in the box, the text is kept in its thread and nothing is sent. On a thread linked to a workflow, **Ask again** asks first. An answer that is lost is never followed by a second try.
- Fixed: a first message could go to a thread opened while its own was being made, and the thread list stayed that of the workspace that was left.
- Fixed: **Fork from here** made the fork but showed an error in place of opening it.
- No workflow schema or SQLite change.

### A persona begun from the prompt library (Phase 185)

- A thread's **Persona** opens a dialog in place of the browser's one-line prompt: a prompt of the workspace's library that has a system prompt can be chosen to begin from, and the text can be kept in the library under a name for other threads.
- Fixed: a persona of several lines lost its line breaks when it was opened and saved again.
- No API, workflow schema or SQLite change.

### A monthly number of runs (Phase 184)

- `monthly_run_limit` on a workspace's budget (`PUT /api/workspaces/{id}/budget`, and **Runs per month** under Analytics): how many runs the workspace may start in a calendar month (UTC). `0`, the default, is no limit; left out of a save, it stays as it was.
- A run asked for past the limit is kept as a failed run (`run_limit_month_runs`) none of whose steps was started, however it was asked for: by hand, webhook, schedule, app, routine or replay. Going on from a checkpoint is refused with 409 instead.
- Every run is counted, limit or not (`month_runs`, `month_runs_refused` and `runs_blocked` in `GET /api/analytics/costs`). Sub-workflow runs are part of the run that called them. A run that is deleted stays counted.
- New SQLite table `workspace_month_runs` and one new column; `user_version` stays 72. No workflow schema change.
- Fixed: `reddington doctor` and the self-check in System Health could call a whole database damaged (`vtable constructor failed: knowledge_chunks_fts`) when another process made or dropped a table at the same moment. The file is now looked at as it is at one moment.

### A thread asks its local model for a name (Phase 183)

- `POST /api/chat/sessions/{id}/title/suggest`: the thread's own model, if it is a local one, is asked once for a name, from the first message and the first answer to it, and the thread gets it. **Suggest name**, beside **Rename** on the thread's line, does the same.
- Nothing is asked on its own: a new thread is still named after the beginning of its first message.
- Held by the server, not by the button: one call at a time a thread (409), three a minute (429 with `Retry-After`), an answer of at most 256 tokens.
- A cloud provider is never asked (409): neither the messages nor the cost go anywhere. Neither is a harness, a disabled provider, a thread without a message, or one whose first messages look like they hold a secret.
- An answer that holds no name leaves the name as it was (502 `no_title`), and so does a rename made while the model was answering (409).
- No workflow schema or SQLite change.

### A webhook answered with a file of the File Vault (Phase 182)

- A `respond` step takes `content_type: "file"` with `file_id` (the id of a file, as it is) and `file_inline`: the webhook's caller gets the file's bytes, with the type it was stored with and its name, as a download. Asked to be shown in place, PNG, JPEG, GIF and WebP images, PDF and plain text are sent `inline`; any other type stays a download.
- The run keeps the file's id, not its bytes. The file has to be in the workflow's own workspace when the step runs; if it is not, the step fails with the reason.
- The saved workflow names the file, and that is what allows its webhook to hand it over: a placeholder in `file_id` is refused when saved, so no caller has a say in which file is sent.
- When the reply is sent, that permission is looked at again together with the read: the webhook is still there, unchanged and on, the workflow and the file are in its workspace, and both the revision that ran and the one published now name the file in that step. Otherwise the caller gets a 500 `response_file_unavailable`, the same for every reason.
- In the editor: "a file from the File Vault" under **Sent as**, with the file's id and a "show it in the browser" box; the body fields are hidden for such a step.
- The n8n converter's note for a Respond to Webhook node that answered with binary data now says what to set here.
- No workflow schema or SQLite change. A binary from before this phase refuses a workflow document that carries `content_type: "file"`, `file_id` or `file_inline`.

### A cron line may begin with a seconds field (Phase 181)

- A cron line of six fields begins with the seconds: `30 0 9 * * *` is 09:00:30 every day, `*/10 * * * * *` every ten seconds, `5,50 30 9 * * MON-FRI` twice within 09:30 on weekdays. The field takes what the others take (a number from 0 to 59, a list, a range, a stepped range, `*`, `*/N`). A line of five fields is read as before and fires as the minute begins; so does one of six whose seconds are `0`.
- A time zone before the line and a `jitter:` after it work as with five fields. On a trigger and on a routine.
- The n8n converter keeps a seconds field that is not `0` (it used to leave such a schedule as a manual trigger); one that is `0` is dropped, as before.
- The message for a line that is none of the schedule forms now names both: "a cron expression of 5 fields (or 6, with the seconds first)".
- The scheduler looks once a second, so a time is run up to about a second late, as an `interval:` always was. No workflow schema or SQLite change.

### A workflow's own count of runs that keep their data (Phase 180)

- `run_keep.success_count` and `run_keep.failure_count`, beside the minutes of Phase 108: the newest runs of the workflow that ended that way, that many (1 to 100,000), keep their input and outputs. An older one loses them at the janitor's next pass; it stays listed and can no longer be replayed.
- Counted among the workflow's runs that ended the same way (succeeded, or not), with or without their content and whatever revision they ran with. A run is held to the count of the revision it ran with. With minutes and a count both set, the content goes at whichever is reached first; the instance's own bounds hold beside them.
- In the editor: two fields in the `•••` menu, after the two keep times. Nothing is stored for it; SQLite `user_version` stays 72 and the workflow schema is unchanged.
- A binary from before this phase refuses a workflow document that carries a count (the setting takes no field it does not know).

### A schedule that repeats may be spread with `jitter:` (Phase 179)
- A schedule line that repeats may end with `jitter:` and a length of time from 1 second to 1 hour: `0 9 * * * jitter:5m`, `@every 15m jitter:30s`, `TZ=America/Sao_Paulo 0 9 * * MON-FRI jitter:10m`. Each of its times then runs from none up to that much later. It is read on a schedule trigger and on a routine.
- How much later is worked out from the trigger's place (workspace, workflow and node) or the routine's id, and from the time itself: triggers written alike start at different moments, and the same trigger gives the same moment for the same time after a save, a change that leaves the line as it is, or a restart. Nothing is kept for it: no SQLite change and no workflow schema change.
- A cron line keeps each of its times: one run for each, also when the workflow is saved after the line's own time and before the moved one. An interval has no times of its own: each wait is the interval and up to the jitter more.
- The trigger's line reads `cron 0 9 * * *, each time up to 5m later · next <time>`, with the moved time; the canvas badge ends with `+≤5m`. The schedule field's hint says how it is written.
- Refused when the workflow or routine is saved, with what `jitter:` takes: one that is not written last, a length that is not one, more than 1 hour, and a jitter on a line that fires once (`at:`, `in:`).
- A schedule without `jitter:` is what it was.

### `reddington doctor` says whether an installation is in order (Phase 178)
- New command `reddington doctor [--json]`. Without a server, from the environment and the database the server would start with, it makes a list of checks and says for each whether it is `ok`, a `WARNING`, `FAILED` or `skipped`, with what to do about it. Exit code 0 when nothing failed (warnings included), 1 when something did, 64 for a wrong flag.
- The settings a start refuses are read as the server reads them, and every wrong one is reported in the same run (the server stops at the first): the address (`REDDINGTON_ADDR`, and whether anything answers there now), the members file (`REDDINGTON_AUTH_FILE`), workers (`REDDINGTON_WORKER`, `REDDINGTON_WORKERS`), the sandbox, the harnesses and the limits. It also says when the isolation this process can give a session is less than the settings ask for.
- The database file: missing (a warning; it is not created), not a database, written by a newer Reddington (failed), or of an older layout (a warning: it is not opened, because opening is what brings it up to date, and a backup comes first). A database of this binary's layout is opened and checked.
- The Studio's self-check has four more checks, used by the command and by **Run Self-Check** in System Health alike: SQLite's own integrity check of the file, enabled model providers whose key variable is not set (or no enabled provider at all), credential profiles whose variable is not set, and failed runs waiting in the dead-letter queue. The last three are warnings.
- `POST /api/system/self-check`: each check now has a `level` (`ok`, `warning`, `failed`) and, where there is one, a `fix`. `ok` keeps its meaning: a warning does not make a check or the report not ok. System Health shows a warning as `WARN` with its fix under it.
- Only the names of variables are read and shown, never what they hold. No SQLite change and no workflow schema change.

- **The write check of the self-check** (in the Studio and in `reddington doctor`) is one transaction now, committed to the file. It made, emptied and dropped its scratch table `reddington_self_check` step by step: stopped half-way it left the table behind, two checks at once could meet each other's table, and a table of that name that was already there was emptied and dropped. Now a check that fails or stops half-way leaves nothing, a second check waits for the first, and anything already bearing that name is left as it is: the check fails and says so.
- The doctor is not read-only on a database of this binary's layout: it opens it as the server does, and the write check commits a transaction that leaves no table and no row. This is written in the limits.

### A schedule that fires once, a length of time after it is set (Phase 177)
- A schedule line `in:30m` (also `in:90s`, `in:2h`, `in:1d`; one unit, from 1 second to 365 days) fires once, that long after the line is set, and never again. It is read where `at:` is: on a schedule trigger and on a routine.
- The time counts from when the line is first set there: when the workflow's triggers are registered with it, when the line is changed to it, or when the trigger or routine is turned on again. Saving the same line again leaves the time where it stands, waiting or fired; a run by hand of a routine leaves it waiting.
- The trigger's line reads `once, 30m after it was set · next <time>`, and `· no further run` once it has fired. The canvas badge reads `ONCE • in 30m`.
- No time zone goes before it (a length of time follows no clock), and a workflow's `time_zone` is not written before it. What is not a length is refused when the workflow is saved, with what `in:` takes.
- No SQLite change: the time is the trigger's or routine's own next run time. No workflow schema change.

### Several runs are replayed by one call (Phase 176)
- `POST /api/runs/replay` with `{"run_ids": [12, 15, 19]}` replays each named run as `POST /api/runs/{id}/replay` does: a new run with the same input and the revision the run ran with. From 1 to 50 runs, each named once.
- Each run is replayed on its own, in the order asked. The answer is 200 with two lists: `replayed` (`run_id`, `new_run_id`, `revision`) and `refused` (`run_id`, `error`, `message`). A run that is not there (`not_found`), is still open or past its keep time (`conflict`), or finds the queue full (`capacity`) is refused with the reason its own replay would give, and does not stop the others.
- A call that is itself refused replays nothing: no run, more than 50, a run named twice, something that is not a run number, or a body that is not that JSON answer 400; a body over 16 KiB answers 413.
- When the Studio has members, the call takes an editor's or the owner's sign-in or API key, like the replay of one run; with MCP supervision on it takes the operator's sign-in, as that replay does.
- In the Studio, the run history drawer has **Replay failed runs shown**: it replays the failed runs in the list (not the cancelled ones), the oldest 50 at most, after asking once, and says which could not be replayed and why.
- Nothing remembers a call: sent twice, it replays the runs twice. There is no deleting of runs, and no replay of every run a filter matches beyond those the list shows.
- The button sends one call at a time: while one is on its way it reads **Replaying…** and takes no second one. The page never sends the call again by itself. When no clear answer comes back (the connection drops, a 5xx, an answer that is not JSON) it does not say "nothing was replayed": it reads the list again and says that some of the runs may have been replayed.
- Under MCP supervision the call is refused whole for anyone but the signed-in owner, with nothing admitted and no falling back to the plain replay; program tests show it with supervision switched on without a sandbox.
- The route is in the API description (`replayRuns`). No workflow schema or SQLite change.

### A wait is ended before its time by a call (Phase 175)
- `POST /api/runs/{id}/waits/{node_id}/resume` ends a `wait` step that is waiting: the run carries on now instead of when the wait's time comes. The step hands on what it was given and, beside it, `resumed`: `by` (`"call"`), `at_ms` and `body`, the JSON the call sent (any JSON up to 64 KiB, or nothing, which is kept as `null`). The steps that follow see it.
- Only a wait that is waiting is ended, and only once: a step that is not a wait, a wait not yet reached, one whose time has come, one already ended by a call, and a wait of a run that is cancelled or over all answer 409 and change nothing. Of several calls at the same moment one is taken. An unknown run answers 404; a body that is not JSON answers 400 and the wait goes on waiting.
- When the Studio has members, the call takes an editor's or the owner's sign-in or API key, like cancelling a run. The address holds no secret of its own: it is not a link to hand to an outside service as it is.
- In the Studio, a sleeping step listed under **Sleeping steps** has a **Resume now** button.
- The n8n converter turns a Wait node that resumed on a webhook call into a wait that such a call ends, as long as n8n's own limit when that was a length of time up to 24 hours, and 24 hours otherwise. It used to become a 1 second wait. The report says the address is not n8n's resume URL.
- The wait's own time comes first. A call is taken only while the server's clock is before the wait's time; from that instant on it answers 409 (`this wait's time has come: it carries on by itself, and a call no longer ends it`) and changes nothing, also when the worker is late or stopped and has not ended the wait yet. The wait then ends by its time when a worker comes, once, without `resumed`.
- A wait still ends by itself: there is no wait without an end, and none longer than 24 hours. A key-shaped text in the body is blanked before it is kept.
- New event kind `step.wait_resumed`. The route is in the API description (`resumeWait`). No workflow schema or SQLite change.

### A form asks for a number, a date and an e-mail address; n8n's form pages converted (Phase 174)
- The in-run form (`human_input`) takes three more field types. `number` keeps a number: `12`, `-0.5` and `1e3` typed into it, or sent as text, are handed on as numbers, and a whole number stays whole. `date` takes a day that exists, written `YYYY-MM-DD`. `email` takes one address, `name@domain`. The server checks each answer whoever sends it and names the field it refuses; the page uses the browser's own number, date and address fields.
- A typed field that is left empty is missing when it is required. When it is not, a number is handed on as `null` and a date or address as an empty text. A value given beforehand (`default_value`) has to be of the field's type, or the workflow is not saved.
- The n8n converter turns a Wait node that resumes on a form, and a Form node's page, into a `human_input` node with the same questions: text, long text, number, date, e-mail and one-choice fields. A password, a file, a hidden field, custom HTML and a choice of several boxes are left out, and the report says how many. The answers are under `values` by keys made from the labels, which the report lists. For a Form Trigger the report gives the input schema to publish the workflow with as a form app.
- The published form's page draws `date`, `email` and `select` (with `options`) fields beside text, number and boolean, and reads `format`, `enum` and `required` of an input schema written as a JSON Schema.
- Changed: a published form whose input schema is a JSON Schema with a `required` list no longer requires the fields the list leaves out; an `integer` field is a number field; a number field left empty sends `null`, not `0`. An n8n Wait on a form used to become a one-second wait.
- No password field: what is typed into a form is kept in the run. No file field, no field for a time of day, no lowest or highest number.
- No workflow schema or SQLite change.

### The Studio's own streams wait for their reader only so long (Phase 173)
- The stream that shows a run's text on the canvas (`GET /api/runs/{id}/tokens/stream`) waits for a reader who is connected and not reading for `REDDINGTON_STREAM_READER_WAIT_SECS` in all (30 by default), as the streams of published workflows and webhooks have since Phase 169. After that the stream is over for that reader: what was queued can still be read, no `end` event follows, and the reader no longer holds the stream's task or its place among the readers of the run's live text. The run is not affected, and its text can be read again from a new stream.
- The last event of a chat stream (`done` or `error`) and of an Arena stream is handed over within the same wait. The reply or the comparison is stored before it, as before.
- Each reader given up on is counted in `streams_stalled` (`GET /api/system/health`, under `protection`). One who hangs up is not counted.
- Changed: before, these three waited for their reader without a limit. A reader who reads, however late, gets what it got before while there is room for what is written.
- No workflow schema or SQLite change.

### A step waits as long as its model provider asked (Phase 172)
- A model provider that answers 429 or 503 and names a wait (`Retry-After` in seconds or as a date, or `retry-after-ms`) is not asked again before that time: the step's retry waits for it, in whole seconds rounded up. Until now every retry came 100 or 200 ms after the failure, whatever the provider said.
- A wait is kept whole or not begun, never cut short. Five minutes is the longest a step waits because a provider asked: a provider that asks for more (301 s, a quarter of an hour, a day) is not called again by that step, which fails at once with `…, longer than the 300 s a step waits; not tried again`. The same when the run has a time ceiling (`limits.max_seconds`) and the wait would not end before it: `…, and the run's time ends before that; not tried again`. The failed step takes its `on_error` path if it has one; otherwise the run is in the dead-letter queue, where it can be started again by hand.
- A provider cannot shorten the delay a node was given (`retry.backoff_ms`), nor add attempts: three by default, or what the node's `retry` says.
- The step's failure says what was asked and what was done about it: `transient: the provider asked for N s before another call; scheduled M s after this one` while it waits (M is N, or the node's own longer delay). Every `step.retry_scheduled` event now carries the time the step is due again (`wake_ms`), and the run's event list shows it as **Next try**.
- For the `llm` node, and for the first call of an `agent` node that has no fallback provider. A `router` node passes a provider that asks for a wait over at once, as it does one that failed.
- Changed: a retried step whose provider named a wait now takes that long to be tried again, and one whose provider named a wait longer than five minutes, or than the run has left, is not retried. A refusal that names no wait, or any other failure, is retried as before.
- No workflow schema or SQLite change.

### Copies and a reply address on an e-mail, and n8n's Send Email node converted (Phase 171)
- A notify node on the `email` channel takes three more lines: `email_cc` and `email_bcc` (addresses separated by commas, `{{...}}` allowed) and `email_reply_to` (one address). **Cc**, **Bcc** and **Reply-To** in the node editor.
- A hidden copy is given to the mail server and written nowhere in the message. An address named in more than one line gets one copy, under the first of To, Cc, Bcc that names it. All three together name ten addresses at most, as `email_to` alone did; one address the server refuses, and nobody gets the message.
- Who got a hidden copy is not in what the node hands on. A node's output goes to the nodes after it, and can be what a published workflow (`/api/run/{slug}`, `/v1/chat/completions`, `/v1/responses`, as JSON or as a stream), a webhook or a workflow that calls this one answers with: its `payload` names the sender, `to`, `cc` and `reply_to`, and no `bcc`. The hidden addresses are kept in the notification's record (`GET /api/notifications`, read signed in), and the editor's own test of a node shows them.
- A node without these lines, or whose lines come out empty, sends the message it sent before, with the `Message-ID` it had. Who else gets a message is part of which message it is: with copies the id is another.
- The converter turns n8n's Send Email node (`emailSend`) into such a node: sender, addresses, copies, reply address, subject and text. It is converted as a dry run that reads its server from `N8N_SMTP_URL`: the account is a credential in n8n and is in no export. The report names what is not carried: the HTML form, attachments, names beside addresses, a sender read from the item, "send and wait for an answer".
- Changed: an `emailSend` node in an n8n export used to become a pass-through `set` node; it now becomes a notify node that shows its message and sends nothing until the operator names the server and switches the dry run off.
- No workflow schema or SQLite change.

### An OpenAI-shaped request that is safe to send again (Phase 170)
- `POST /v1/chat/completions` and `POST /v1/responses` read the `Idempotency-Key` header, as `POST /api/run/{slug}` does since Phase 163. The same key with the same input answers with the run the first request started, with the header `Idempotent-Replayed: true`, and starts nothing; with another input it is refused (409); a key that is empty, longer than 255 characters or not visible ASCII is refused (400).
- The object answered to a request sent again is the first one: the same `id`, the same `created` (when the run was started, not when the repeat arrived), the same text and usage. A run that gave no answer gives the same error again and is not tried again.
- With `stream: true`, a request sent again is a stream too: the stored answer in one piece if the run has ended, the rest of the answer as it is written if it has not.
- A key is one of the publication, not of the endpoint: the same messages sent to the other OpenAI-shaped endpoint under the same key are the same run, in that endpoint's shape; the workflow's own endpoint is given another input and refuses the key.
- Changed: a client that already sent this header to these two endpoints was ignored and started a run each time. It now gets the first run again, or 409 if it reuses one key for different requests.
- The OpenAPI document names the header on both operations. No workflow schema or SQLite change.

### A published workflow and a webhook answer while the model writes (Phase 169)
- `POST /api/run/{slug}` with `Accept: text/event-stream` answers as server-sent events: `run` when the run is admitted, `text` for each piece of the answer, then `done` (the object a caller without the header reads) or `error`. The `text` events together are the answer as text. Without the header the endpoint answers as before.
- A webhook trigger takes `response_mode: "stream"` (schema 29, as the other modes): the same events, with `done` carrying the summary a webhook answers with by default. The trigger's history records the run also when the caller hangs up.
- Text is sent while the model writes it when the workflow ends in one `llm` node, whole words only and redacted as the stored answer is. Any other workflow sends its answer in one piece when the run ends. A stream never says `done` over text the stored answer does not begin with: it ends with `error` (`answer_changed`).
- A request that is not admitted (unknown slug, wrong key, a full queue, a webhook's wrong secret) is refused as JSON, as before. `Idempotency-Key` works with the stream: a request sent again streams the first run's answer and starts nothing.
- The hosted page `/app/{slug}` shows a chat answer while it is written.
- The n8n converter turns `responseMode: "streaming"` into `response_mode: "stream"`.
- The Studio's trigger editor offers the new mode in **Answer the caller**. No SQLite change.
- A caller who stays connected and does not read is not waited for without end. A stream holds eight events its caller has not read yet; when that is full, its writer waits for the reader `REDDINGTON_STREAM_READER_WAIT_SECS` (30 by default) in all, counted over the whole stream and not started again for each event. After that the stream is over for this caller, as for one who hung up: what was queued can still be read, and it then ends without `done`. The run goes on, the call is counted and a trigger's history records how the run ended, once; nothing is cancelled and nothing runs again. Counted under `protection.counters.streams_stalled` in `GET /api/system/health`.
- Changed for the OpenAI-shaped streams too (`/v1/chat/completions` and `/v1/responses` with `stream: true`), which waited in the same way: such a stream now ends without `[DONE]` or its closing events when its reader stops reading for that long. A caller who vanishes before the first event is now counted as a call, as one who hangs up later already was.

### One time zone for a whole workflow (Phase 168)
- A workflow takes `time_zone`: a zone name such as `America/Sao_Paulo` or a fixed offset such as `-03:00`. Three things follow it, each only where it names no zone of its own: the schedules of the workflow's triggers, `{{$now}}` and `{{$today}}` in any text a step fills in, and the date operations of a `transform` step without `utc_offset`. A workflow without the setting reads the clock in UTC, as before, and is written as before.
- A schedule takes the zone when the workflow's triggers are registered, and the registered line shows it (`TZ=America/Sao_Paulo 0 9 * * *`). A line that starts with `TZ=` keeps its own zone; `@every` and `interval:` follow no clock and are left alone. A newer revision in another zone moves a registered schedule when the triggers are registered again, as a newer schedule line does.
- A step reads the zone of the revision its run was started with, the revision it reads its nodes from. A revision saved in another zone while a run is under way, or before it is replayed, does not move that run's clock; a run started afterwards reads the new zone. A run started when the workflow named no zone stays on UTC. Only the zone is kept: `{{$now}}` is the moment the step reads it.
- The zone is not a variable: no token names it and a `code` step is not handed it. The expression preview, which has no run in hand, reads the clock of the newest saved revision.
- A zone this host cannot read is refused when the workflow is saved.
- The n8n converter keeps `settings.timezone` as the workflow's `time_zone`, beside the zone it already wrote into each schedule, date step and `$now`. The instance default (`DEFAULT`) and a name that cannot be read here are not carried, and the report says so.
- In the Studio: **Time zone** in the workflow's settings, beside the run ceilings.
- Fixed: the storage tests named their databases by the nanosecond alone, and two tests started in the same nanosecond failed one of them; the name now also counts.
- No workflow schema or SQLite change.

### What a node has under its settings (Phase 167)
- A node takes `notes` (1 to 2000 characters of plain text) and `notes_in_flow`. The note is kept with the node, shown in its editor, as its tooltip on the canvas and, with `notes_in_flow`, its first line under the node's name. A run does not read it. A note that looks like it holds a credential is refused at save. Notes need workflow schema 31.
- Retry: `retry.max_retries` goes up to 4 (five attempts; it was 3) and `retry.backoff_ms` up to 5000 (it was 250), the ranges n8n's Retry On Fail offers. Workflows that set neither are unchanged.
- The n8n converter carries a node's Retry On Fail (`retryOnFail`, `maxTries`, `waitBetweenTries`, with n8n's own defaults of three tries a second apart), On Error (`continueRegularOutput`, and the older `continueOnFail`) and its note (`notes`, `notesInFlow`). The report names what is not carried as it was: tries or waits above the ranges here, an error output (`continueErrorOutput`), Execute Once, a note cut to length or left out because it looks like a credential.
- In the Studio: **Notes** and **Show the note under the node's name on the canvas** in the node's editor; the retry fields take the new ranges.
- The parity matrix keeps the row "Per-node settings" as `Partial` (it was first written as `Has`, and corrected after review): Always Output Data and Execute Once have no equivalent without an item model, and an n8n error output is not converted into an `error` branch. The summary table is the count of the rows, and a test now counts them.
- No SQLite change.

### A webhook whose callers sign the time with the body (Phase 166)
- With `auth: signature`, a webhook trigger's `options.signature_time` takes `stripe` or `slack`: the caller signs the time of the call together with the body, and a call whose time is more than five minutes from the server's clock, either way, is refused. A call caught on its way and sent again later is of no use, and its time cannot be changed without the signature failing.
- `stripe`: `Stripe-Signature: t=<seconds>,v1=<hex>`, signed over `<t>.<body>`. Several `v1` are taken (a secret being replaced is signed with the old and the new), eight at most; other schemes in the header are passed over.
- `slack`: `X-Slack-Signature: v0=<hex>` with `X-Slack-Request-Timestamp`, signed over `v0:<t>:<body>`.
- The time is seconds in digits only. Each form has its own headers: `signature_header` is refused beside `signature_time`, as is `signature_time` with another sign-in or with `files`.
- In the Studio: **What the caller signs** under the signature sign-in, and a copyable example for each form.
- Unset, the body alone is signed, as in Phase 164. No workflow schema change (schema 30, as the other webhook options).

### A webhook whose callers sign the body (Phase 164)
- A webhook trigger's `options.auth` takes `signature`: the caller sends the HMAC-SHA256 of the body, made with the value of the trigger's `secret_env`, as 64 hex digits or base64, with or without `sha256=` before it. The secret itself is not sent. This is how GitHub, Shopify and others sign what they deliver.
- The signature is read from `X-Hub-Signature-256`, or from the header named in `options.signature_header`.
- The signature header is not handed to the workflow and is not kept in the trigger's history.
- Refused at save: `signature` without `secret_env`, a `signature_header` that is not a plain header name or that carries another credential, `signature_header` with another sign-in, and `signature` together with `files`.
- In the Studio: **Signature of the body** under "Callers sign in with", a field for the header, and a copyable example that signs with `openssl`.
- No workflow schema change (the option belongs to schema 30, as the other webhook options). The other sign-ins are unchanged.

### A published request that is safe to send again (Phase 163)
- `POST /api/run/{slug}` reads an `Idempotency-Key` header (1 to 255 visible ASCII characters). The same key with the same input answers with the run the first request started, with the header `Idempotent-Replayed: true`, and starts nothing; with another input it is refused (409). Two requests at once with one key are one run. Without the header nothing changes: each request is a run.
- The caller's key is not stored. The run keeps a hash, of a shape no other key can have (`p:` and hex; every other key is an id, which holds no colon), and in a new column `runs.idempotency_domain` the publication that admitted it. A key is answered only with a run that publication admitted under it: the run API cannot name a published request's run, a published request cannot name a run of the run API, and a row that holds the same text without being the publication's is refused (409), never reused.
- A key belongs to the publication (the same one through a new slug, or switched off and on) and to the sign-in it asks for: after the endpoint asks for another sign-in, or none, a key used before names nothing there.
- The column is added when the database is opened; the version number does not change. Rows written before have no domain: they are the run API's.
- A request sent again is the run it was, on the revision it ran, also after a publication held to its tests has moved to a newer revision.
- `POST /api/runs` takes its existing `idempotency_key` as an `Idempotency-Key` header too; if both are sent they must be equal (400 otherwise).
- The OpenAPI document names the header on both operations, and the Studio's copyable `curl` for a publication sends one.

### A monthly limit that stops model calls (Phase 162)
- A workspace budget gains `enforce` (off by default; **Stop model calls at the limit** in Analytics → Costs & Budget). With it on and a limit above zero, a step that calls models (`llm`, `agent`, `crew`, `router`, `compare`, `loop`) is not handed out once the month's metered spend of the workspace's runs has reached the limit: the step fails with `run_limit_month_budget`, the run ends as a dead letter, and no model is called. Steps that call no model still run.
- Inside a step, a further model call is refused once the step's own calls have spent what the month had left when it started.
- `GET /api/analytics/costs` gains `month_metered_cost_usd` (what the limit is held against) and `budget_blocked`; with `enforce` on, `budget_status` and `budget_used_pct` follow that figure instead of the older per-step estimate; `GET /api/runs/{id}/limits` answers `stopped_by: "month_budget"`.
- A workspace's first budget saved without `enforce` behaves as before: it reports and stops nothing. A later save that leaves `enforce` out (or sends `null`) changes the limit and the warning and leaves the switch as it was; only `"enforce": false` turns it off.
- A spend belongs to the workspace its workflow was in when the step's spend was first written (`run_model_spend.workspace_id`), and stays there if the workflow is later moved: a workflow cannot carry its history out of a workspace's month, or bring it into another's. Spend rows from before the column are given, at the first opening of the store, the workspace their workflow is in then.
- A month's spend is what was written in that calendar month (UTC), whenever the run began (`workspace_month_spend`, one row a workspace a month): a run that began last month and calls a model this month spends this month's limit, and a step's spend written again later charges the later month only what it added. A store from before the table is given what its spend rows hold, each in the month it was last written in.
- No workflow schema change; the SQLite version number stays, and both columns and the month table are added when the store is opened.

### Workflows as files and the audit log, from a shell (Phase 161)
- `reddington export <WORKFLOW_ID> [--revision N] [--out FILE]` prints the bundle the Studio's **Export JSON** gives. `reddington export --all [--workspace ID] --out DIR` writes one `<id>.json` per workflow. A file is replaced whole or not at all; a workflow whose bundle holds raw secret material is not written, is listed under `refused`, and the command ends with status 1.
- `reddington import <FILE>... [--workspace ID] [--replace]` takes bundles, `{"workflow": ...}` and plain documents (2 MiB each, 256 files). Every file is read and checked before the first is written. Without `--replace` it is the Studio's import: an id that is taken gets another, reported as `renamed_from`. With `--replace` the document is the next revision of the workflow with its id, and an equal document writes nothing.
- `reddington audit [--workspace ID] [--entity TYPE] [--action ACTION] [--actor ID] [--search TEXT] [--limit N] [--format json|csv]` prints the audit log, newest first.
- What `import` writes is in the audit log under the actor `cli` (role `local`).
- Fixed: the audit log's search (`q`, the Audit tab's search box) looked only among the newest events, four times the limit, so an older event that matched was not found. The words are now part of the query.
- No workflow schema or SQLite change.

### The list of runs, narrowed by the database (Phase 160)
- `GET /api/runs/history` used to read the newest runs (four times the limit) and filter those: a failed run older than that was never listed under `status=failed`. The filters are now part of the query, so a page holds the newest runs that match, however far back they are.
- New filters: `workflow_id`, `started_after` and `started_before` (milliseconds, or text such as `2027-01-05`, `2027-01-05T09:00:00-03:00`; UTC without an offset; from included, to not), and `before` (a run id: the last run of the page before) for older pages.
- `status` takes `succeeded`, `failed` (dead letter or cancelled), `queued`, `running`, `waiting_human`, `dead_letter`, `cancelled`, or `all`. Any other word is answered `400`; it used to list nothing. `trigger_type` takes any source a run can have (`mcp` too), not only four.
- Run history drawer: a status list, "Started from" and "to" on the browser's clock, "This workflow only", **Clear**, and **Load older runs** under the list. Nothing added to the header.
- The answer is the same list as before; no workflow schema or SQLite change.

### A workflow's steps read its own workspace, or none (Phase 159)
- Variables, credential profiles, files, data tables, the cache, knowledge, notifications, agent memory, the dead-letter queue and the audit trail belong to a workspace, and a step finds its workspace through its workflow. Where that lookup failed, the `default` workspace stood in: eighteen places said `unwrap_or_else(|_| DEFAULT_WORKSPACE…)`. None does now.
- One lookup decides, `workspace_for_workflow`. A workflow that was never saved (no row, no revision: a draft previewed in the editor) is in the default workspace, as before. A workflow that has revisions is in the workspace its row names, and when that row cannot be read the error is returned.
- Shown before it was changed: with a workflow in another workspace and its row removed from outside while its run waited, the next step filled `{{vars.…}}` from the default workspace's variable. Now the step is not run: it is retried as a step that could not be settled and the run ends in the dead-letter queue (`lease_attempt_limit`), with nothing of the default workspace in it.
- A model step used to read the files its input names from every workspace when its run's workspace could not be read ("no workspace" meant "any"). It now reads none.
- The expression preview of a draft uses the variables of the workspace it is previewed in; it used those of the default workspace whichever workspace was asked for. A saved workflow is previewed with its own workspace's variables.
- Three callers that turned a failed variable lookup into "no variables" (an MCP tool step, the cache and data-table previews) now return the error.
- Nothing in the product removes a workflow's row, so no workflow that worked before behaves differently. No schema or SQLite change, no new dependency.

### Email from a notify node (Phase 158)
- A notify node has a sixth channel, `email`: one plain-text message through an SMTP server. The title is the subject and the message is the text; `email_from` is the sender and `email_to` up to ten addresses separated by commas, which may hold `{{...}}`.
- The server and the account come from one environment variable, named in `smtp_url_env`, that holds `smtps://user:password@host` (TLS from the first byte, port 465) or `smtp://user:password@host` (STARTTLS, port 587). Only the variable's name is stored. The value is read by the helper process that sends the message; it is not in a run, a notification, an answer or the database.
- TLS is not optional by accident: on `smtp://`, a server that offers no STARTTLS gets neither the account nor the message. A relay that takes plain connections is named with `?tls=none` at the end of the URL, by whoever sets the variable. A certificate that does not verify fails the step; `SSL_CERT_FILE` and `SSL_CERT_DIR` of the server's environment are passed to the helper, for a mail server behind a private authority.
- One refused address and nobody gets the message. The addresses are checked after `{{...}}` were filled in: plain `name@domain`, no display names, at most ten.
- What a run's input puts into the title cannot add a header or an address: the subject is one line.
- A dry run (the default) and the editor's **Test / Preview Payload** show sender, addresses, subject and text and send nothing. In plan mode the node is a dry run, as on the other channels.
- A message that could not be handed over is in the notifications as failed, with a reason in fixed words (`the mail server refused a recipient, so nothing was sent (SMTP 550)`). What the server said is not repeated.
- Refused, sent, or not known. From the moment the text of a message is written to the mail server until its answer is read, the server may have taken it. A connection that is lost or goes quiet then, a helper that does not answer in time, and a server that stops with a message on its way are no longer failures like the others: the step stops with `the message was written to the mail server and no verdict came back: it may have been delivered and is not sent again`, and no retry of the node sends it again. A refusal the server did give (before or after the text) delivered nothing, and the node's retries apply to it as before.
- Each live email step keeps a receipt in SQLite (`notify_email_receipts`: `started`, `sent`, `refused`, `unknown`), written under the step's lease before the message leaves. A step that is run again reads it first: `sent` finishes the step without sending, `started` or `unknown` stops it, and only a refusal or no receipt sends. The janitor marks as `unknown` an attempt whose step nobody runs any more (a cancelled run, a worker that stopped).
- Every attempt of a step gives its message the same `Message-ID` (`<reddington.<run>.<node>.<digest>@<sender's domain>>`), and the reason of an uncertain delivery names it: that is what to look for in the mail server's log. Replaying the run sends a new message with a new id.
- `GET /api/system/health` → `protection.email_deliveries` counts `in_flight` and `unconfirmed`.
- SQLite: the notifications table names the channels it takes, so it is made again once, with its rows, when a database from before this change is opened. `user_version` stays 72, and an older binary still reads the database.
- Not in this change (Cc, Bcc and Reply-To came in Phase 171): HTML, attachments, Cc/Bcc/Reply-To, display names, addresses outside ASCII, OAuth2 sign-in to the mail server, the n8n Send Email node in the converter.
- No workflow schema change, no new dependency: the helper uses Python's own `smtplib`.

### A schedule that fires once (Phase 157)
- A schedule can be one time and no other: `at:2027-01-05T09:00:00Z`, with an offset (`at:2027-01-05T09:00-03:00`), or on a zone's clock (`TZ=America/Sao_Paulo at:2027-01-05T09:00`). Without an offset or a zone the time is UTC. It works on a schedule trigger and on a routine.
- It fires once. Afterwards the trigger stays registered with no next run, and its line reads `once at 2027-01-05T12:00:00Z · no further run`. Saving the workflow again does not arm it again; a new time does.
- A time that is already behind when it is saved is registered and does nothing, with the same line. It is not refused, so a workflow whose time has passed can still be edited and saved.
- A time that was missed while the server was down fires when it is back, also if the workflow was saved again in between. A trigger paused through its time does not fire when resumed.
- On a zone's clock, a time in an hour the clock skips lands after the change, and a time in an hour that comes twice is the first of the two.
- Refused when saved: a date without a time, a time that is none, an offset together with a zone.
- The editor's schedule field takes the line; the time zone field applies to it as to a cron line. The canvas badge reads `ONCE • 2027-01-05 09:00`.
- Not in this change: a relative time (`in 20m`), a list of times, a routine fired by its own supervisor in the smoke (the routine paths are checked when created and run by hand).
- No schema or SQLite change, no new dependency.

### Files on a webhook (Phase 156)
- A webhook trigger can take files. With `options.files` it reads a `multipart/form-data` body (the text fields become the body's fields, the file parts become files) and a body of a type that is not JSON, text, XML or a form (the whole body becomes one file, named by `Content-Disposition` when that names it).
- The files go into the File Vault of the workflow's own workspace. The run is handed `attachments` (for each file: `field`, `file_id`, `filename`, `mime_type`, `size_bytes`, `sha256`, `kind`) and `file_id`, the first file's id, where a `media` node and a multipart part of an HTTP node look for one. Nothing of a file's content is written to the run.
- Up to 4 files of 10 MiB a call, 12 MiB a call in all, 32 parts, 16 KiB of text in a form. A webhook without the option reads its body as before, up to 64 KiB.
- A webhook that takes files needs `secret_env` or `allowed_ips`: files are stored, and not from whoever finds the address. A caller who is not let in is answered without their body being read.
- With files on, `file_id` and `attachments` are the server's to write: a form field of either name is not handed on, so a caller cannot point the workflow at another file of the vault.
- A call that does not become a run (a method the trigger does not take, a test call nobody listens for, a full queue) leaves no file: what was stored for it is taken back.
- A field sent more than once is a list. A file name is only ever a file name (`../../x` is `x`).
- The trigger's editor has a **Take files** box with the other webhook options.
- Not in this change: files without a secret or an address list (a public upload form), a file larger than 10 MiB, removing the files with the run, files on the chat or channel gateways.
- No schema or SQLite change, no new dependency. `raw_body` and `files` cannot both be set.

### Files stored for a run are held until the run has them (Phases 155 and 156)
What review of the two changes above asked for, before the second was merged.
- **No other workspace.** A file from a webhook, a kept response and a file sent in a form used to fall back to the `default` workspace when the workflow's own could not be read. They now fail instead: nothing is stored in, or read from, a workspace that is not the workflow's.
- **The webhook is checked again once its body is in.** A body takes time to arrive. Before anything is stored or handed on, the webhook at that address must still be the registration the caller was checked against: the same workflow and step, the same secret variable and options, the workflow in the same workspace. Otherwise the call is answered `409 changed` and nothing of it is kept. This holds for every webhook, with files or not.
- **A JSON body cannot name a file either.** On a webhook that takes files, `file_id` and `attachments` are taken out of a JSON body as they are out of a form.
- **Receipts.** A file stored for a run that does not hold it yet is written together with a receipt (table `file_receipts`), in one transaction. The call that queues the run, or that finishes the step, lets the receipt go. A receipt still there after ten minutes is settled at start and by every janitor pass: the file stays if a run names it after all, and is deleted if none does. So a server that stops, a caller that hangs up or a delete that fails no longer leaves a file nothing names.
- **A kept response is stored and its step settled in one database call.** The step must still be leased to the worker (a run cancelled, or a lease lost, while the request was out stores nothing), the workflow must be in the workspace it was in as the request left, and the file is deleted if the step cannot be finished.
- **A file name is checked before the request leaves.** `response_file.filename` that is no file name once its template is filled in fails the step without the request being sent; it used to fail after the response had come back.
- **Only so many bodies with files in memory.** `REDDINGTON_WEBHOOK_FILES_AT_ONCE` (1 to 64, default 4) calls are read at once; one more is answered `429 busy` with `Retry-After: 1`, unread. Only a caller who would be let in takes room.
- `GET /api/system/health` shows `protection.held_files`: files waiting for a run, and calls with files in memory.
- The table is made where it is missing and SQLite `user_version` stays 72. No workflow schema change, no new dependency.
- Not changed: a step whose lease is lost is run again by the queue, as every step is, so its request is sent again; the file of the lost attempt is not kept. Other nodes (variables, credential profiles, cache, data tables, knowledge, media, notify, web extract) still read the `default` workspace when the workflow's cannot be read; that is its own change (Phase 159, above).

### A response kept as a file (Phase 155)
- The HTTP node can keep what it downloads. With `response_file` the response is not read into the step's output (32 KiB of text): it becomes a file of the File Vault, in the workflow's own workspace, and the step hands on `file_id` and `file` (`filename`, `mime_type`, `size_bytes`, `sha256`, `kind`). Up to 10 MiB, the size of a File Vault file.
- The file's name is `response_file.filename` when given (a template: `report-{{input.id}}.pdf`), else the name the other side gives in `Content-Disposition`, else the end of the address, else `response`. A name is only ever a file name: letters, digits, dots, dashes, underscores and spaces, never a folder. A name of the node's own that is not one fails the step.
- `file_id` is at the top of the output, where the next step looks for it: a multipart part of another HTTP node (`{"name": "file", "file_id": "{{input.file_id}}"}`, Phase 154) or a `media` node.
- Only a success is kept. A response with another status is read as before, with its body in the output and no file. A response larger than 10 MiB, or with no body, fails the step with the reason; so does a vault that is full (256 files).
- Nothing of the content is written to the run. While it is received the body is in a private temporary file of the server (mode 0600 in a folder of mode 0700), removed when the step ends, however it ends.
- The node's editor has a **Response file** block, closed until used.
- Not in this change: keeping the pages of a paged request (refused when saved), removing the file with the run (files stay in the vault until deleted there), cURL's `-o`.
- No schema or SQLite change, no new dependency. A node without the field answers as before.

### Form bodies in the HTTP node (Phase 154)
- The HTTP node sends two more kinds of body. `body_form` is a form sent as `application/x-www-form-urlencoded`: each value is a template and is encoded after it is filled in, so what a field of the input holds cannot add a field or end one. `body_multipart` is a form sent as `multipart/form-data`: a list of parts, each a text (`value`, a template) or a file of the File Vault (`file_id`, a template too, so the id can come from the step's input).
- A file part sends the file's own name and type, or `filename` and `content_type` when given. Up to 16 parts, 4 of them files, 10 MiB of files together.
- A file is looked for in the workflow's own workspace only. An id of another workspace, of a file that was removed, or that is no id fails the step before anything is sent, with the reason (`body_multipart: part "file" names no file of this workspace's File Vault`).
- A node has one body: `body_json`, `body_text`, `body_form` or `body_multipart`; two are refused when the workflow is saved. A form writes its own `Content-Type`, so a header of that name beside it is refused, as are part names and file names with quotes or line breaks.
- **Import cURL** now keeps the text parts of `-F` and `--form-string` as `body_multipart`. A file of the computer the command ran on (`-F file=@report.pdf`) is still left out, and named: add the part with the id of a File Vault file.
- The node's editor has a **Form body** block, closed until used. A form filled in beside another body is refused when the workflow is saved, with the names of the fields that are filled in, so no body is dropped without a word.
- Nothing of a file is written to the run: the step's output is what the other side answered, as for any HTTP step. A plan (dry run) names the parts, not their text or content.
- Not in this change: paging with a multipart body (refused), a part with headers of its own, streaming a file larger than the File Vault takes (10 MiB).
- No schema or SQLite change, no new dependency. A workflow without these fields is read, saved and sent as before.

### Listening for a test call on a webhook (Phase 153)
- A webhook trigger has a test URL, `/api/webhook-tests/{path}`, beside its live one. **Listen for a test call** in the trigger's editor opens it for one call, for two minutes; the call that arrives runs the workflow and is shown in the editor (method, headers, query, body), with the run it started. Its body becomes the test payload, so **Test Fire** sends it again.
- It is taken while the trigger is paused too, which is when a workflow is still being built. The live URL of a paused trigger still answers `409`.
- The test URL is no second way in. It answers `404` unless an editor is listening on that trigger, takes one call and closes, and that call has to pass every check of the live URL first: the method, the secret or sign-in of the trigger, its allowed addresses and browser origins, the body limit. A call that is refused does not use up the one call.
- What the editor shows is what the workflow was handed: the headers that carry a credential (`authorization`, `cookie`, the trigger's secret, API keys) are not in it. A test call is a real run, recorded in the trigger's history with `test call · ` before its preview.
- Listening is kept in the memory of the server that was asked: it is not written to SQLite, a restart forgets it, and with several servers behind one address the call has to reach the one that listens. At most 32 triggers listen at once, and what arrived stays readable for ten minutes, for at most 64 triggers (the oldest goes first).
- Routes: `GET`/`POST`/`DELETE /api/triggers/{id}/listen` (an editor's, as the other trigger routes) and the public `/api/webhook-tests/{path}`, which answers under `REDDINGTON_PUBLIC_HOSTS` as the live URL does.
- No schema or SQLite change, no new dependency, no change to what the live URL answers.

### An OpenAPI document of the API (Phase 152)
- `GET /api/openapi.json` serves an OpenAPI 3.1 document of the routes a program uses: signing in, workflows (list, save, read), runs (start, read, list, events, cancel, replay), publications (list, publish, read, take back), what a publication answers (`/api/run/{slug}`, `/v1/models`, `/v1/chat/completions`, `/v1/responses`, `/mcp`, `/mcp/{slug}`), health and metrics. 21 paths, 24 operations. The file is `src/openapi.json`, built into the binary; with sign-in on, anyone who may read may read it.
- It is checked, not only written: a smoke test calls every operation on a running server, with and without sign-in, and each answer has to be a status the document lists with a body that fits the schema given for it. 92 of the 116 answers the document lists are provoked this way; the other 24 (a full queue, the test gate, a run past its keep time, a run longer than the wait, a member with no role of the Studio) are named in the test.
- Writing it against the server corrected the description in four places before it was published: cancelling a run that is over answers `409`, not the run; taking a publication back keeps it, disabled, and is `204` again the second time; publishing is the owner's, not an editor's; `/api/run/{slug}` takes a bare text as the prompt and counts a text twice against the 64 KiB input limit.
- The file is in `src/` and not in `docs/` because it is compiled in: the Docker image and a fixture build of the tests copy `src/` and leave `docs/` out, and neither compiled while it was there. A test now holds it in a directory every build copies.
- The publish dialog has a **Download OpenAPI** button.
- It does not list every route: the Studio's own routes (the editor, chat, arena, integrations, tables, files and the rest) are left out and may change with the editor.
- No schema or SQLite change, no new dependency, no change to what any route answers.

### Published workflows answer the Responses API (Phase 151)
- `POST /v1/responses` runs a published workflow asked for in the newer OpenAI shape: `model` (`reddington/{slug}`), `input` (a text, or a list of messages with text parts) and `instructions` (sent first, as the system's message). It is the same run as a chat completion, under the same key of the publication.
- The answer is one `response` object with one assistant message, its text and the token counts of the run. With `stream: true` it is the typed events of that API (`response.created` … `response.output_text.delta` … `response.completed`) while the model writes, under the rules of the chat stream (Phase 102): whole words, redacted as the stored answer is, completed only when what was sent is how the stored answer reads, `response.failed` otherwise.
- What a workflow cannot honour is refused (`400`) before a run starts, not ignored: `tools` of the caller's own, `previous_response_id` and `conversation` (responses are not stored), `prompt` templates, `background`, and input that is not text (images, files, tool results).
- Behaviour change, also on `/v1/chat/completions`: the `502`/`504` answer of a run that gave no answer now carries `x-should-retry: false`. The run happened, and a client that retries a 5xx by itself started the workflow again each time: measured with the official OpenAI Python SDK, one failed call was three runs before and is one now.
- The publish dialog shows an example for the route.
- No schema or SQLite change, no new dependency.

### Published workflows as MCP tools (Phase 150)
- The server speaks the Model Context Protocol over Streamable HTTP. A published workflow is a tool named by its slug, with the publication's title, description and input fields; a call runs the workflow and returns its output (as text, and as data when it is an object).
- `POST /mcp` lists every published workflow of a workspace (`?workspace_id=` for another). It belongs to the Studio's API: with sign-in on it needs an editor, by a person's session or an API key (Phase 107).
- `POST /mcp/{slug}` serves one published workflow to a caller outside the Studio, under the key of that publication (`auth_env_var`), like `/api/run/{slug}`. It answers under `REDDINGTON_PUBLIC_HOSTS` too.
- A call waits up to 50 seconds. A run that is not over by then, or that waits for a person, is named in the answer and read later with the `run_result` tool, which every endpoint has. The answer carries a `run_ref` (128 random bits) and `run_result` reads by it alone, never by the run's number, so one caller cannot read the run of another by counting.
- Runs started this way are ordinary runs with the trigger source `mcp`.
- The publish dialog shows a client entry for the workflow, with the key named by its variable.
- Tools only: no resources, prompts, sampling, server-sent stream, session or batch. Protocol versions 2025-11-25, 2025-06-18 and 2025-03-26.
- No schema or SQLite change, no new dependency.
- Phase numbers of this line of work jump from 108 to 150: the numbers in between are used by the other line of work.

### A workflow's own keep time for run data (Phase 108)
- A workflow may set `run_keep: {"success_minutes": N, "failure_minutes": M}` (each optional, 1 to 5,256,000): how long its runs keep their input and outputs after they end, apart for runs that succeeded and runs that ended any other way. In the editor: `•••` > **Keep run data after success (min)** and **Keep run data after failure (min)**. Empty leaves those runs to the instance.
- Past its minutes a run is treated as a run past `REDDINGTON_RETAIN_RUN_DAYS` (Phase 100): it stays listed with its state, times and steps, loses what it carried, and can no longer be replayed. With a keep time on the instance too, a run goes at whichever comes first.
- A run is judged by the revision it ran with: saving a setting does not reach back to earlier runs, and removing it does not spare the runs that had it.
- Works with no keep time on the instance. The janitor does it on its timer; nothing is stored for it, and a pass that finds no run due takes no write lock.
- The audit entry of a retention pass gains `runs_by_workflow_setting` when runs went this way.
- n8n import: `saveDataSuccessExecution: "none"` and `saveDataErrorExecution: "none"` become one minute, and the report says how that differs.
- No schema or SQLite change.

### API keys for programs (Phase 107)
- `reddington api-key <name> <editor|viewer> [--days N] --write`, on the server's machine, makes a key for a program (a CI job, a script, a monitoring system) and appends it to the sign-in file. The key is printed once; the file holds its SHA-256, as it does for a person's token. An owner then presses **Reload members**, or the server is restarted.
- The program sends the key with each request as `Authorization: Bearer <key>`. There is no sign-in step and nothing to renew: a viewer key reads (the metrics page of Phase 106 included), an editor key also builds and runs. What a key does is in the audit log under its name.
- `--days` (1 to 3650) gives the key an end; past it the key is refused, also in the middle of being used. Without `--days` the key works until it is removed.
- A key is never an owner and never an agent profile. Members, the audit log, credentials, providers, publishing and the other owner-only actions stay with people.
- Keys are listed with the people under Audit > Members, marked "API key" with their end date. An owner changes a key between editor and viewer or removes it there; either holds from the next request.
- A key does not sign in at `POST /api/session`, and a person's sign-in token is not accepted as a key.
- Only with sign-in configured (`REDDINGTON_AUTH_FILE`). Without it nothing changes. The sign-in file stays readable by a server from before this phase as long as it has no key in it.
- Fixed in the documents: a session lasts 30 minutes; the Phase 106 notes said one hour.
- No schema or SQLite change.

### Metrics for a monitoring system (Phase 106)
- `GET /api/system/metrics`: the numbers of System Health in the Prometheus text format (version 0.0.4), with the access of System Health. 19 families: runs by state, steps in the queue, workers, the dead-letter queue by status, model calls, tokens and estimated cost of workflow runs, what the guards did, live text held, database size, process memory and start time.
- No label carries a name a user chose (workflow, workspace, provider), so the page does not grow with use; nothing on it is content, an address or the name of a variable.
- System Health links to the page.
- Fixed: the database size in System Health counted the database file only, which reads as one page (4096 bytes) while recent writes are still in the write-ahead log. It now counts the file and its log.
- No schema or SQLite change.

### A keep count for run data (Phase 105)
- `REDDINGTON_RETAIN_RUN_COUNT` (1 to 10,000,000, off by default): the runs that ended last, that many, keep their input and outputs. An older run is treated as a run past `REDDINGTON_RETAIN_RUN_DAYS` (Phase 100): it stays listed with its state, times and steps, loses what it carried, and can no longer be replayed.
- With both set, a run loses its content at whichever comes first.
- Every run that ended counts, a sub-workflow's run included. A run that has not ended is neither counted nor taken.
- `protection.retention` in `/api/system/health` and the audit entry of a retention pass gain `run_count`; the System Health panel shows it.
- No schema or SQLite change.

### Pagination in the HTTP node (Phase 104)
- An HTTP node can ask for page after page in one step: `http.pagination`, and a **Pagination** block in the node's parameters. Five ways an API names its next page: a page number or an offset in a query parameter, a cursor from the response, the next address in the response, or the `Link` header. GET and POST only.
- The step hands on `items` (of all pages), `pages`, `page_stop` and `more`. It stops at an empty page, when no next page is named, at `max_pages` (1 to 50, default 10), at a response that is not 2xx, or when the items no longer fit a step's output.
- Every page is asked for on the host of the first address, with the node's credential; a next page on another host fails the step and nothing is sent there. An API that names a page already read, or answers the same items twice in a row, fails the step.
- The `Link` response header is now among the headers an HTTP step hands on, paged or not.
- The n8n converter says that a node's pagination was not converted. No schema or SQLite change.

### A time ceiling for a run (Phase 103)
- `limits.max_seconds` (1 to 604,800) and **Max seconds / run** in the editor: how long one run may take from when it is asked for until it ends, waits included. `REDDINGTON_RUN_MAX_SECONDS` sets it for every run; the lower value applies. Off by default.
- A run past its time is stopped wherever it stands: at the queue, asleep in a wait node, waiting for a person, or in the middle of a step, whose call is dropped. The step carries `run_limit_time` and the run is dead-lettered like any failed run.
- Checked once a second by the server, by `reddington worker` and by `reddington run`. The n8n converter carries `settings.executionTimeout` over.
- A model call that is dropped because its run was cancelled or stopped at its time ceiling is now counted in the run's spend: the prompt sent, and for an `llm` node the text received by then. Before, a call in progress when a run was cancelled was not counted.
- `protection.run_limits` in `/api/system/health` gains `max_seconds`. No schema or SQLite change.

### Date functions of expressions in a time zone (Phase 83)
- New expression function `date_in: "zone"`: the same moment on the clock of a time zone or offset (`{{$now | date_in: "America/Sao_Paulo" | date: "HH:mm"}}`). `date_add` takes a zone as a third value and then keeps the time of day on that zone's clock across a change of clock. 34 functions.
- The n8n converter writes `date_in` with the n8n workflow's time zone after every `$now`, where this system knows the zone. Before, a converted `$now` was always UTC.
- `{{$now}}` and `{{$today}}` are unchanged (UTC). An unknown zone leaves the token as written. No schema or SQLite change, no new dependency.

### Run up to a node (Phase 82)
- A run can stop after one node: `stop_after` in `POST /api/runs`, `--stop-after NODE` in `reddington run`. That node and every node that leads to it run; every other step is settled without running, flagged `not_run`, and writes, sends and calls nothing. The run's `output` is the node's own.
- **Behaviour change:** **Execute step** in the node editor and the ▶ button on a node now run up to that node. Before, both ran the whole workflow. **Execute workflow** is unchanged; **Run Up To Selected Node** is in `Cmd/Ctrl+K`.
- On the canvas the nodes that were not run show as skipped, not as succeeded. A replay of such a run, also from the dead-letter queue, stops after the same node.
- A condition, a switch or a join outside the part that runs still decides its branch. No schema or SQLite change: the request is the run's `run.stop_after` event.

### An n8n Merge node becomes a join (Phase 81)
- The n8n converter turns a Merge node into a `join` with one input per connected input of the Merge, wired by input number (up to 8). Before, the Merge became a placeholder and the second connection into it was dropped, which cut the workflow in two.
- The join's output is the list of what each branch produced (`inputs.0.value`, `inputs.1.value`), not n8n's merged items; the report says so for each Merge. The Merge's mode is not carried over.
- A Merge with fewer than two connected inputs stays a pass-through; a second connection into one input and a connection that loops back from after the Merge are dropped, each with its reason. Compare Datasets stays a placeholder.
- Converter only: no runtime, schema or SQLite change.

### Conditions with more comparisons and several tests (Phase 80)
- Workflow schema 32. A `condition` node takes, besides `exists`, `eq`, `gt` and `lt`: `missing`, `ne`, `gte`, `lte`, `contains`, `not_contains`, `starts_with`, `ends_with`, `matches` (a `*`/`?` pattern), `empty`, `not_empty`, and `all` / `any` over 1 to 16 tests. Each is in **Comparison** in the node editor.
- The first four comparisons are stored as before and need no new schema, so earlier workflows read and run unchanged; another comparison in a document of an older schema is refused with the version it needs.
- The n8n converter keeps an If node with several tests (AND / OR) on one `condition`, and converts "starts with", "ends with", "is empty" and "is not empty". Before, such a node became a placeholder.
- Limits: numbers are whole numbers only; a group does not hold another group; no regular expressions; comparisons are case-sensitive; one field against a fixed value, not against another field. No SQLite migration, no new dependency.

### Date operations in a time zone (Phase 79)
- The **UTC offset** field of the transform node's date operations (`utc_offset` on `date_now`, `date_format`, `date_add`, `date_extract`, `date_round`) also takes a zone name such as `America/Sao_Paulo`, read from the system's time zone database like a schedule's zone. The offset is then the zone's at the date in question, daylight time included.
- In a zone, adding days, weeks, months or years keeps the time of day on the zone's clock across a change of clock; adding hours or less is exactly that long; rounding goes to the start of the unit on the zone's clock. A time the clock skips moves ahead by the skip.
- The n8n converter writes the n8n workflow's time zone into converted Date & Time steps where this system knows the zone.
- A fixed offset reads as before, and `date_diff` is unchanged. A zone name the system does not have is refused at save with the reason (before, every zone name was refused). No schema change, no SQLite migration, no new dependency.

### Schedules in a time zone, with names and shortcuts (Phase 78)
- **Time zone.** A cron line can be read on the clock of a zone: `TZ=America/Sao_Paulo 0 9 * * MON-FRI` (also `CRON_TZ=`). The zone is a name of the operating system's time zone database (`/usr/share/zoneinfo`), a fixed offset (`-03:00`) or `UTC`. Nothing is bundled and there is no new dependency: where the system has no database, a zone name is refused at save with the reason and an offset still works. The Docker image now installs `tzdata`.
- **Clock changes.** A time of day follows the zone through daylight-time changes. A time the clock skips runs once, at the change; a time the clock shows twice runs the first time only. A line whose hour or minute starts with `*` follows the hours that pass: every hour is every real hour.
- **Names and shortcuts.** `JAN`–`DEC` and `SUN`–`SAT` in the month and weekday fields, in lists and ranges, in any letter case; `@hourly`, `@daily`, `@midnight`, `@weekly`, `@monthly`, `@yearly`, `@annually`.
- **Editor.** A schedule trigger has a **Time zone of the cron line** field with suggestions; it is written before the line and read back from it.
- **Everywhere a schedule is read**: workflow triggers, routines and the n8n converter, which now keeps the time zone of the n8n workflow's settings where this system knows it and converts cron lines that use names.
- An interval (`@every`, `interval:N`) takes no time zone and is refused with one. Schedules without a zone are read as before, in UTC. A schedule may now be 160 characters long (was 80). No schema change and no SQLite migration.

### Deactivate, duplicate, copy and paste a node (Phase 77)
- **Deactivated nodes.** A node can be kept in a workflow and switched off (`disabled: true`): a run skips it and hands on what it received, unchanged. It is skipped before anything else is decided about it, so it is not planned, its pinned output is not used, nobody is asked to approve it and no worker picks it up. The run's timeline marks the step `deactivated` and its events carry `step.deactivated`. A root, a condition, a switch and a join cannot be deactivated (there is no single input to hand on) and are refused at save with the reason.
- **Editor.** `D` on the canvas, the power button that appears on a node, the checkbox in the node editor and the command palette switch the selected node off and on; a deactivated node is drawn faded with a dashed border and an `OFF` badge.
- **Duplicate.** `Ctrl/Cmd+D`, the button in the node editor or the command palette add a copy of the selected node on a branch of its own from the same node before it, so the flow that was there is unchanged.
- **Copy and paste.** `Ctrl/Cmd+C` keeps the selected node in the browser; `Ctrl/Cmd+V` adds it after the selected node, in the same workflow or another one (which then takes the schema the node needs). Undo takes each of these back.
- **Preflight** does not check what a deactivated node would need (a missing provider, an unset variable).
- **Converter.** A node deactivated in n8n stays deactivated; where a node of its kind cannot be, the report says it will run.
- Workflow schema 31. `disabled` on a node needs `schema_version` 31 and is refused in an older document with the version it needs; a document without it is unchanged and the editor writes 31 only when a node is deactivated. No SQLite migration.

### Webhook options: sign-in, addresses, browser origins and the raw body (Phase 76)
- **Basic and JWT sign-in.** A webhook trigger can ask its callers for a user and password (`options.auth: "basic"`; the variable named by `secret_env` holds `user:password`) or for a token signed with the secret (`options.auth: "jwt"`; HS256 only, `exp` and `nbf` are honoured, an unsigned token or another algorithm is refused). What a verified token claims is handed to the workflow as `webhook.jwt`; the token is not. Without `options.auth` a webhook signs callers in as before.
- **Allowed addresses.** `options.allowed_ips` lists the addresses or CIDR ranges (up to 32) that may call; any other caller gets 403 and the refusal is recorded in the trigger's events. The address is the connection's own, so behind a reverse proxy it is the proxy's.
- **Allowed browser origins.** `options.allowed_origins` lists the pages (up to 16, or `*`) that may call the webhook from a browser: their preflight (`OPTIONS`) is answered and the answer carries `Access-Control-Allow-Origin`. A webhook that lists none refuses a page served elsewhere with 403, as every webhook did; no other route is opened.
- **Raw body.** With `options.raw_body` the body is handed on as the text that was sent, under `body`, instead of parsed.
- **Editor.** The four options are fields of the trigger node, shown for a webhook; the curl example follows the sign-in chosen.
- **Converter.** An n8n Webhook node's `ipWhitelist`, `allowedOrigins` and `rawBody` are converted; its Basic and JWT authentication is named in the report with what to set, since n8n keeps the credential outside the export.
- Workflow schema 30. `options` on a trigger needs `schema_version` 30 and is refused in an older document with the version it needs; a document without it is unchanged and the editor only writes 30 when an option is set. No SQLite migration.

### Fixes from a review of the whole codebase, part 13: sandbox allowance and slots (Phase 75)
- **What cannot be read counts as over the disk allowance.** When a sandbox's folder was measured, anything that could not be read was skipped, so files kept under folders nested past the longest path the system opens were outside the allowance. Such a sandbox now reads as over its allowance until it is removed.
- **Sandboxes of ended runs make room when slots run short.** With a sandbox per run (`REDDINGTON_SANDBOX_SCOPE=run`) each one kept its slot for the idle time (24 hours by default), so a thousand runs in that time used every slot and the next run was refused. From 900 slots in use, the janitor removes what ended runs left, the 25 used longest ago per pass, until there is room again. A run still going, a chat thread's sandbox and the shared sandbox are never taken this way.

### Fixes from a review of the whole codebase, part 12: prompts, preflight, model import and compute hosts (Phase 74)
- **A deleted starter prompt stays deleted.** The starter prompts were put back every time the prompt list was read and every time the server started, so deleting one had no lasting effect. They are now given only to a library with nothing in it (a new workspace, or one whose prompts were all deleted).
- **Preflight warns of a provider nothing answers at.** A node on a provider with no address the server can call (a local runtime with no base URL and no `REDDINGTON_LLAMA_PORT`) passed preflight without a word and then got a stand-in reply or failed. The report now carries the warning `provider_not_callable`; it does not block the run.
- **Model import under a container host name.** Importing a llama.cpp server found at `host.docker.internal` (the address the shipped Docker setup uses) was refused, and every other model selected with it was dropped. It is registered through its OpenAI-compatible address. A model that cannot be registered is now left out with its reason and the rest are imported; the Studio shows the reasons instead of calling every skipped model a duplicate.
- **A compute host that floods the connection is cut off.** Everything a host sent was held in memory and measured afterwards, so a host that never stopped writing grew the server's memory until the call timed out. Reading stops at what the call accepts.
- **A command longer than the idle allowance runs to its end.** A session was marked as used when a command started and not again until it ended, so a command longer than the host's idle allowance had its session ended, and itself stopped, midway. The session is marked as used while the command runs.

### Fixes from a review of the whole codebase, part 11: outputs that did not fit (Phase 73)
- **A long page no longer fails its `web_extract` step.** A step hands on at most 64 KiB, and the node hands on the page twice (as markdown and as text). A page in a script other than Latin failed at the default `max_chars` of 12,000; any long page failed from about 33,000 characters. The output is now cut to fit, the form that was not asked for first, and says so: `truncated: true` and `truncated_fields`.
- **Links and headings are bounded.** A link label or heading is cut at 300 characters, and a link whose address is longer than 2,000 characters (a `data:` address) is left out.
- **A long text response no longer fails its `http` step.** A response over the 32 KiB the node reads was reported as a passing fault: the request was sent again for every attempt and the step then failed with no reason. A text response is handed on cut at 32 KiB with `truncated: true`. A JSON response that is too large fails at once with the reason, because half a JSON document is of no use.
- **A response in another script.** The HTTP and web-extract helpers wrote their answer with every non-ASCII character escaped to six bytes, so a response under the limit could be too large for the runtime to read. They write UTF-8.
- **A table no longer fails its `media` step.** A file's rows were handed on three times (`records`, `meta.records`, `meta.preview_rows`) next to its text twice (`text`, `prompt`), so a table of a few hundred rows failed. When the output does not fit, the copies in `meta` are dropped and the rest is cut: the rows are kept longest in `parse_table` mode, the text in the other modes. A prompt the run brought itself is never cut.
- **A file's extracted rows are stored redacted and within a size.** The text of an uploaded file was redacted and its rows were not; they were also stored whole, up to the size of the file, and returned with every listing. Rows are kept up to 128 KiB (`records_kept` says how many when some were left out; `row_count` stays the number in the file).

### Fixes from a review of the whole codebase, part 10: health, counts and checkpoints (Phase 72)
- **System health says why it is degraded.** `GET /api/system/health` has an `issues` list, and `status` is `ok` only when it is empty. With steps waiting and no worker alive it used to stay `ok`; it is now `degraded` with "no worker is alive and N step(s) are waiting to run". `providers.callable` counts the providers that are enabled and can be called.
- **Analytics count each call.** A `compare` node's candidates were counted once per provider for the whole history, and only for a provider with no other call, while the winner was counted again with the time all candidates took. Each candidate of each comparison is now one call. A node on a branch that was not taken is no longer counted as an invocation.
- **A checkpoint node no longer fails a run because of what the run carries.** A prompt longer than 4,096 bytes, with a carriage return, or with text that reads as a credential made the step fail. The summary is cut to size and what is stored is redacted.
- **A checkpoint node at the limit replaces its own oldest checkpoint.** At 512 checkpoints every run through a checkpoint node failed. The node now replaces the oldest one it made itself (`checkpoint_replaced` in its output) and never one made by a person or another node.
- **Model spend of a step whose settling write failed is kept.** It was stored only when the step was dropped; a settle that failed (a lease that had passed on, a busy database) lost it, and the run's ceilings did not see it.
- **Publishing into a workspace that does not exist stores nothing.** The workflow was saved in the default workspace and the request answered 404.
- **A workflow's audit history stays with the workflow.** Saving a revision from another workspace moved the history there.
- **Backups on file systems without hard links.** `reddington backup` failed on FAT, exFAT and some network shares. The copy is now written to a file created as new; a file already at the destination is still never replaced.
- **Explorer lists.** The credential list shows a saved profile and drops a deleted one at once; an "Unpublish" that fails says why; publishing redraws the published list when it is on screen.
- **Pending human-input forms keep what is typed.** Every event of a run rebuilt the forms, wiping a half-written answer. A form that is already shown is left as it is.
- **Workspace tables.** With the create form shown in the Explorer and in the drawer, the drawer's form answered "Enter a table name." because the first form's fields were read. Opening the drawer also replaced whichever Explorer tab was open with the table list.

### Fixes from a review of the whole codebase, part 9: helpers, imports and the chat panel (Phase 71)
- **Passwords in addresses are refused when a workflow is saved.** An `http` or `web_extract` node with `https://user:password@host/` was stored with the workflow and refused only when the step ran. It is now refused at save.
- **An `@` after the host is part of the address.** `https://medium.com/@author` and `?email=a@b.c` were refused as "credentials".
- **A model that accepts only its default temperature is asked again without one.** Calls are sent with `temperature: 0`; a provider that answers HTTP 400 about the temperature used to fail every call.
- **`NaN` and `Infinity` in a response.** The HTTP, MCP and model-discovery helpers read them and wrote them back as invalid JSON, so the step failed on the helper's own answer. An HTTP body with them comes back as text; an MCP or discovery answer with them is refused as invalid.
- **Dead-letter replay that outlasts its request.** A replay still running after 16 s was reported as failed and its entry stayed open even when the run then succeeded. It is reported as still running, and the entry is settled when the run ends (watched for up to six hours; not across a server restart).
- **Harness secrets cut between two pieces of text.** Values given to a harness were hidden in each streamed piece on its own, so a value split across two pieces reached the screen and the stored reply. Text is now held back while its end could be the start of a value or a key; thoughts and plan entries are checked for key shapes too.
- **Spec import.** A server given as a path (`/api/v3`) or not at all takes its address from `base_url` or from where the spec was downloaded, or the import is refused with the reason: it used to store operations that could never run. A description that mentions `Bearer …` is left out and reported in `skipped` where it used to refuse the whole import. A password in a server address is refused.
- **n8n conversion report.** A Wait longer than a day, a Wait for a webhook, form or moment, and "at least"/"at most" tests (which differ for decimals) are now listed in the report.
- **OAuth2 token variables** count as configured for connectors and credential profiles once the connection is authorized.
- **Chat panel.** The reply being streamed and its permission cards survive a redraw of the panel; a permission answer goes to the thread that asked; searching threads no longer swaps the open conversation; a message that could not be sent goes back into the box.
- No workflow schema change, no SQLite migration, no new Rust dependency.

### Fixes from a review of the whole codebase, part 8: a side chat a model answers, presets that start (Phase 70)
- **Side chat is answered by a model.** `POST /api/side-chat/threads/{id}/messages` stored a fixed sentence ("Side chat · …: explored “…” without changing the main run.") as the assistant's answer; no model was called. It now asks a model: the one named in `provider_id`, else the workspace's default provider, then the providers people registered, then the built-in ones, up to three, until one answers. The model is shown the thread's last twelve messages. The answer's `provider_id` says who wrote it, and the panel's status line shows it. When no provider answers, the message is refused with the reason and nothing is stored.
- **MCP stdio commands can name the server's variables.** A stdio server was started with `PATH`, `HOME` and the connector's one secret, so a server that needs two variables, or its secret as an argument, could not start. Leading `NAME=value` words of the command are the server's environment, and `{env:NAME}` anywhere stands for that variable of the Reddington server, read when the server is started and stored nowhere. Only the variables a command names are passed.
- **Slack and Postgres presets can start** (`SLACK_TEAM_ID={env:SLACK_TEAM_ID} npx …`, `npx … server-postgres {env:DATABASE_URL}`); they were offered as ready and could not. **Google Drive** is no longer offered as ready: its reference server signs in to Google in a browser on the server first.
- **PDF text without `pdftotext`.** The fallback collected whatever stood between two parentheses in the file, which for compressed PDFs is bytes; that noise was stored as the document's text and given to models and search. Only literals that read as text are kept, and the Docker image now installs `poppler-utils`.
- No workflow schema change, no SQLite migration, no new Rust dependency.

### Fixes from a review of the whole codebase, part 7: imports and switches (Phase 69)
- **Workspace bundle import no longer stops halfway.** Its parts are written one after another, each in its own transaction, so a bundle refused at its sixth part left the first five in. A pass that writes nothing now runs first and makes the same checks: an eval suite's draft, its prompt template and its providers (in the bundle or registered), every knowledge document, every variable key. Only a failure of the storage itself can still interrupt the writing pass.
- **Bundle variables are matched by key.** A workspace holds one variable per key; a bundle whose variable had the same key under another id was refused with 409 after other parts were written. It now updates the variable that holds the key (or skips it in `skip_existing`).
- **Renamed workflows keep their callers.** A workflow whose id belongs to another workspace is imported as `<id>-2`. The bundle's other workflows that call it as a sub-workflow or error workflow went on calling the other workspace's workflow; they are pointed at the new id, with a warning in the summary.
- **Filesystem MCP preset** offered `npx … server-filesystem .`: the server's own folder, which holds the database. It has no default folder now; the command is typed with the folder to expose.
- **CSV exports.** A table column named `id` or `row_key` was left out of the file, its values replaced by the row's own; it is exported as `id (column)`. Cells a spreadsheet would run as a formula (`=`, `+`, `-`, `@` at the start, not a plain number) get a leading apostrophe, in table and audit exports.
- **Eval runs** were tied to the HTTP request: a closed tab left the run `running` for ever. The run now goes on without the browser, and a run left `running` by a server that is gone is closed as `failed` when the next one starts.
- **Skills.** Rolling a skill back restored its on/off switch too, so an agent could turn a skill a person had disabled back on; a rollback now restores the text only. Deleting a skill deletes its version history, so a new skill under the same id cannot be rolled back to the old one's text.
- **Agents on a local llama provider with its own address** (what discovery registers for llama.cpp and Ollama) were given a stand-in reply, because only `REDDINGTON_LLAMA_PORT` was looked at. They call the provider.
- **Harness permission ids** restarted at `perm-1` every turn, so a card left open from an earlier turn answered the next turn's first request. Ids carry the turn's start.
- **Slack mentions** arrive as two events (`message` and `app_mention`) with two event ids and were answered twice. A message is identified by its channel and timestamp.
- **Audit actor** of background work started by a request (compute sessions, rentals) was `system`; it is the person who asked.
- No workflow schema change, no SQLite migration, no new dependency.

### Fixes from a review of the whole codebase, part 6: real answers (Phase 68)
- **Published chat and API answered with the caller's own prompt.** A published workflow that ends in an LLM, agent, crew, router or compare node writes its answer to `reply`, which the answer picker did not read; it fell through to `prompt`, the text the caller had sent. `/v1/chat/completions`, `/api/run/{slug}` and the `/app/{slug}` page now answer with `reply`, and never with `prompt`.
- **`/v1/chat/completions` usage.** `usage` was always zero. It is the run's own record of its model calls (the figures its ceilings are judged by).
- **`/v1/chat/completions` with `stream: true`.** The flag was ignored and the whole object returned, which a streaming client cannot read. It now gets `chat.completion.chunk` frames ending in `[DONE]`: an opening frame when the run is admitted, the answer when it ends, and a closing frame with `finish_reason` and `usage`. A run that fails sends an error frame, never an answer.
- **Connector Check.** `POST /api/mcp-connectors/{id}/check` reported `healthy` whenever the form was filled in. It now asks the server for its tools: `healthy` means it answered (`tools` has the count), and a server that does not answer is `unhealthy` with the reason. The status line shows the answer.
- **Parallel loops over model calls** ran one call at a time and reported `parallel`. They now run four at a time; results keep the order of the items (measured with a 0.6 s model and four items: 2.8 s sequential, 0.8 s parallel).
- **System self-check.** The write check used a temporary table, which passes on a full disk or a read-only volume; it writes to the database file now. The node-registry check compared a constant with itself; it now checks that the engine reads every kind the Studio offers. A new check, `helper_scripts`, fails when the helper scripts are not where the binary looks for them (a binary moved without its `integrations` folder), and health reads `degraded` then.
- **GPU rental whose create call has no clear answer.** A lost call or a provider error (HTTP 5xx) was reported like a refusal, as if nothing existed. It may have created an instance this server holds no id for and cannot destroy: the rental's error, the status line and the audit log now say so and name the label to look for in the provider's console. A plain refusal (4xx) reads as before.
- No workflow schema change, no SQLite migration, no new dependency.

### Fixes from a review of the whole codebase, part 5: the engine and its data (Phase 67)
- **Stopping.** With a Studio tab open (an event stream), the server never finished stopping after SIGTERM: it waited for the stream, a container runtime killed it after ten seconds, and its workers' leases stayed held. It now stops taking work at once and gives requests in hand five seconds.
- **Code node and loops of code.** A script ran while holding the store's one lock, so every request and every worker waited for it (measured: an unrelated request waited 5.0 s behind a 5 s script). Scripts now run with the store free (measured after: 0.01 s).
- **Loop templates.** An item's text was pasted into the template and the result rendered again, so an item containing `{{vars.NAME}}` or `{{input.field}}` had that evaluated. Templates are rendered in one pass; what comes out of a token is never read as a template.
- **Files named by a payload.** An LLM, agent, crew, router or compare step read any file id its input named, from any workspace. Inside a step only the run's workspace is read.
- **Data tables.** Count and delete-by-filter saw only the first 500 matching rows of a table that holds up to 5,000. A delete whose filter value resolved to nothing (a field the input lacks) deleted every row without that column; it is refused now. A delete step lists the first 50 deleted rows and counts them all, so its output fits. **Behaviour change:** deleting rows whose column is empty needs another filter.
- **Webhook query strings** are percent-decoded: `?name=Jo%C3%A3o` reads `João`.
- **Reaching webhooks from outside.** Every route refused a request whose `Host` was not this machine's own name, so a webhook, a channel's inbound route or a published app behind a public name answered 403 unless a proxy rewrote the header. `REDDINGTON_PUBLIC_HOSTS` (off by default; up to eight host names) lets the routes made for outside callers answer under the names listed. The Studio and its API still answer local names only.
- **CI** now runs eleven smokes that existed and were never run, and syntax-checks eleven web modules that were never checked.
- Refuted while checking: the percent-decoders cannot panic on a multi-byte character; the worker name already carried a per-start part; the headless run already loads the instance's ceilings.
- No workflow schema change, no SQLite migration, no new dependency.

### Fixes from a review of the whole codebase, part 4: steps that did not get an answer say so (Phase 66)
- **Agent node.** When the agent's model was asked and failed (and the fallback, if any, failed too), the step succeeded with an invented reply: `<agent> (<harness>) routed to <provider> / <model> [...]: <input>`. The step now fails, so it is retried, routed by **On error** or dead-lettered like any other. **Behaviour change:** a workflow that only "worked" because of that text now fails where its model fails.
- **Agent node with no model to ask.** The built-in local provider with no server configured still gets the placeholder reply, so a first run works without a model; the output now carries `simulated: true`.
- **Compare node.** An agent candidate whose model failed was reported `ok` with the same invented text, and could win **fastest**. It is now `error`, with no reply.
- **Crew node.** A crew in which no member got an answer finished as a success whose result was "could not reach provider ...". It now fails. One member answering is still a result, with the others' failures in the transcript. **Behaviour change:** the built-in crew template needs a model that answers, as the built-in LLM templates always did.
- **Agent step trace.** A tool call that was turned down before it ran (tool not enabled for the agent, or the permission mode does not allow it) was recorded as `invoked: true`. It is recorded as `invoked: false`, with the reason.
- **MCP tool node on a built-in connector.** Nothing is called for a built-in connector, which is a catalog entry; the output now carries `simulated: true`.
- **Chatwoot credential template.** Its header, `api_access_token`, was refused by the rule for header names, so the template could never be applied. Underscores are accepted.
- **Preflight.** A node whose provider is disabled passed the preflight. It now fails it with `provider_disabled`.
- Two smokes encoded the invented replies (one of them sent a made-up key to a public API on every run). They now use a local stand-in model, `tests/stand_in_model.py`.
- No workflow schema change, no SQLite migration, no new dependency.

### Fixes from a review of the whole codebase, part 3: the editor (Phase 65)
- **Hover buttons on a node.** Delete, Pin and Run on a node acted on whichever node was selected, not on the node under the pointer: Delete on one node removed another. They now select their own node first.
- **Run input and workflow JSON.** Since the redesign both boxes sat in a hidden part of the node editor: a run could only be started with `{"source": "editor"}`, **Import JSON** always answered that the (invisible, empty) box was not valid JSON, and **Export JSON** wrote where nobody could read it. They are now in a dialog: **••• → Run input**, and Export/Import open it.
- **A node kept what the form has no field for.** Selecting a memory node that writes a field of its input (`value_path`, as three built-in templates do) answered "Enter a memory value." and the selection could not leave it. Leaving an agent node dropped its `prompt_path`, `timeout_ms` and `allowed_skills`; a checkpoint node lost `memory_keys`.
- **What is typed in the node editor is kept.** **Back to canvas** stores the fields; one that cannot be stored keeps the editor open and says why. Changing On error, Max retries or the permission override no longer resets the other fields. A run event no longer rewrites the field somebody is typing in.
- **Errors in sight.** The status line, the only place errors are shown, was covered by the node editor. The `•••` menu opened behind it. Both are now above it, and opening another view from the header or the rail leaves the node editor first.
- **Unsaved edits.** Opening another workflow, starting a new one, importing one or closing the tab over unsaved edits now asks first. An edit made while a save was on its way is no longer marked as saved.
- **Inserting on a connection.** A node put on a connection of a new workflow made it unsaveable (ports written, schema not raised). The `+` on a connection also opened the node drawer, whose choice was not inserted there; it now opens only its own picker.
- **Field pills.** A pill in the INPUT pane was inserted into a hidden field of another node kind; it goes into the field being edited, at the caret.
- **An MCP tool node added from the Explorer** got the connector's display name as its tool, and failed when run; it now starts without a tool, to be picked with **Discover**.
- **Smaller modules.** Discover tools and OAuth2 Refresh in the integrations hub called POST routes with GET (405). With sign-in on, the CSV export of a table, the `.env` template of the credential profiles and the export of a chat thread were fetched without the session and failed (the template copied the error to the clipboard). A vote in the Arena during a streaming comparison was recorded on the previous one. **Import** of a workspace bundle sent the bundle previewed before, not the one in the form. A workflow test being edited stayed in the form after another workflow was opened. A word such as `task-based` in a node's output was taken for a key and could not be pinned or replayed. The trigger section showed for nodes that are not triggers after a refresh.
- The browser audit gained four steps for these; it now has 20.

### Fixes from a review of the whole codebase, part 2: security (Phase 64)
- **Code node.** The Python sandbox could be left: `json.codecs.sys.modules["os"]` reached the real `os` module, and with it the server's environment (every provider key), files and processes; `"{0.__globals__}".format(print)` read the runner's own globals. It now has three walls that each hold alone. The script is refused before it runs if it names an attribute that starts with an underscore, the frames behind a generator, `mro`, a class definition, or `str.format` on anything but a text written in the script whose fields name whole values. The modules a script sees are copies holding only their public functions. And while a script runs the interpreter itself refuses to open a file, start a process, reach the network or import a module, whoever asks. The runner is started with an empty environment. `strftime` and `strptime`, which never worked in a code node, now do. **Behaviour change:** `text.format(...)` on a variable is refused; write an f-string.
- **Agent file tools.** A link to a file that does not exist yet was followed by `fs_write` and by a transfer from a compute host, which then created that file wherever the link pointed, as the server's user. Such a link is now refused. The shared folder's file tools no longer reach into the folders of other sessions' sandboxes (`.sessions`). A shell command's output is read as it is written and only its end is kept: `yes` no longer fills the server's memory.
- **Redirects.** The `web_extract` node sent its credential again on every redirect, also to another site; it now sends it only to the site that was asked for. The model, OAuth2 token and MCP helpers followed a redirect with their `Authorization` header; they now report the redirect as an error and send nothing after it.
- **Addresses a workflow may not reach.** Carrier-grade NAT addresses (`100.64.0.0/10`, the metadata service of some clouds and every tailnet), IPv4 addresses written inside IPv6 ones (`::ffff:127.0.0.1`, NAT64, 6to4), multicast and reserved ranges count as private, in the Rust check and in the helpers. The helpers resolved a name once to check it and again to connect, so a name could answer a public address to the check and a private one to the connection; the connection now goes to the address that was checked.
- **Docker.** `docker-compose.yml` published the Studio and Ollama on every interface. Without sign-in the Studio obeys any request that names `localhost` as its host, which anyone on the network can write. Both ports are now published on `127.0.0.1`, and the server prints a warning when it listens beyond the machine without sign-in.
- **The workspace a request acts on.** The Studio names the workspace in the address, but six handlers read it only from the body: **Clear workspace cache** emptied the default workspace's cache, a new table was created in the default workspace, and the cache, data-table, notify and web-extract node tests ran against it. They now honour the address. Chat attachments are read only from the thread's workspace.
- **n8n converter.** A credential written into an HTTP Request node was copied into the converted workflow and, with **Save**, stored: a `user:password@` in the URL, query fields such as `access_token` or `api_key`, and the same in a JSON body. They are left out and the report says so.
- **OAuth2.** The page the provider sends the browser back to sat behind sign-in, so with sign-in on an authorization-code connection could never be completed; it is now admitted by its one-time `state`. Two connections whose ids differ only in case or punctuation (`acme-api`, `acme_api`) kept their token under one name, so a node bound to one sent the other's token; the second is refused.
- **Half an answer.** A provider that sent an error in the middle of a streamed answer, or whose stream ended without saying it was done, was reported as a success with the text so far. Both now fail the step, so it is retried or routed. A line of a stream is read up to 64 KiB.
- **Node tests.** **Test** on a `web_extract` or `notify` node failed with an unknown-field error as soon as a credential profile was selected. The test now accepts the profile and sends what the node will.
- No workflow schema change, no SQLite migration, no new dependency. New file: `integrations/net_guard.py`, shared by the outbound helpers.

### Fixes from a review of the whole codebase, part 1: the runtime (Phase 63)
Every source file was read for defects; this part fixes what made the runtime crash, lose or cut data, run a step twice, or report a result it did not have. The security findings and the editor findings follow in their own parts.
- **Crashes.** Text was cut at a byte position in six places, so one accented letter, emoji or CJK character in the wrong spot ended the request, and until now any such failure also locked the database for every later request until a restart. Fixed: knowledge ingestion at a chunk boundary, the guardrail's case-insensitive redaction (`İ` before a blocked word), the code node's script preview, the workflow generator's name and JSON extraction, and the chat API's query decoding. A request that fails this way no longer takes the store with it: the lock is recovered and any half-done transaction is rolled back.
- **Hangs.** A switch rule with several `*` (`*a*a*a*b`) took exponential time while holding the store; matching is now bounded by pattern length times text length. A deeply nested `[[[…` in an imported OpenAPI YAML overflowed the stack; nesting is now read eight levels deep.
- **Steps that ran twice.** A model step's lease lasted 60 s and was never renewed, while its answer may stream for 300 s: the answer was thrown away and the step run again, up to three times, then dead-lettered. A running step's lease is now renewed from its worker's heartbeat. An output that could not be stored (over 64 KiB once the schema report or the agent trace was added) left the step leased, to run again with the same end; it now fails at once as `invalid_output`, and an agent trace that does not fit is left out of the output instead of breaking it.
- **Answers cut to 240 characters.** Router, crew, compare and Arena answers, agent replies (2,048), every text in a code node's result and in a loop item's output, and what a person typed into a human-input form went through the function meant for one-line summaries. They are now kept whole (router, compare, agent and Arena up to 8,192 characters, a crew turn up to 2,000), with credential-shaped words replaced rather than the whole text.
- **Human input.** After a person answered, the run continued from the copy made for display, with long texts cut and some fields replaced. It now continues from the step's real input, which is dropped from the task once it is answered or cancelled.
- **Data from another run.** At run time an expression naming a node that had produced nothing in this run was filled from that node's output in an earlier run, under the workflow's newest revision. A running step now reads only its own run, under the revision the run is pinned to; the editor's preview keeps the earlier-run fallback. The loop node stored that whole scope as its output, which grew with every run until the step failed; and the transform node measured it against the 64 KiB limit. Both now write and measure their own result.
- **Crew, router and compare prompts.** The prompt these nodes assemble while running (task, input, earlier turns) was checked as if a person had typed it into a prompt field: over 4 KiB or with a carriage return, no member or provider was called. Only the size of the whole request (24 KiB) bounds it now.
- **Pinned data.** One pinned node whose data could not be stored made claiming fail for every worker, stopping every run of every workflow. It now fails its own run.
- **Guardrail.** A pattern scan shared 20,000 steps over the whole text and stopped silently when they ran out, so a long text was passed on unchecked after its first few thousand characters. Each position now has its own allowance; a scan that cannot be finished fails the step. The node no longer overwrites the payload's `text` with a 240-character summary.
- **Schedules.** `*/N` in the day and month fields counted from 0 instead of 1 (`*/2` fired on even days). A cron line with both a day of the month and a weekday now follows cron: either one matching is enough (`0 9 13 * 5` is the 13th and every Friday) — **behaviour change**: until now both had to match. A schedule whose next fire was more than a year away (`0 0 29 2 *`) fired, failed to find its next time and was fired again every second for ever; fire times are now found up to eight years ahead, and a schedule with none stops. A schedule is moved on before its run is queued, so a restart while the run is awaited does not fire the slot twice. A scheduled routine in plan mode, or one whose run could not be queued, was fired twice a second for ever; its slot is now used up first.
- **Published APIs.** When a run had not finished within the 20 s wait, `POST /v1/chat/completions` answered `200` with the caller's own message as the assistant's reply. It now answers `504` (`run_unfinished`) or `502` (`run_failed`) with the run id, and `POST /api/run/{slug}` answers `202` with `output: null`. A run that produced nothing has `null` output, never an echo of its input. A trigger fire whose run is still going reads `running`, not `failed`.
- **Costs.** The cost of one model call was charged again on every node after it that carried the reply along, so totals grew with the length of the workflow. The duration of a finished step was rewritten on every refresh. The monthly budget was compared with all-time spend; `GET /api/analytics/costs` now also returns `month_cost_usd`, and the budget status uses it.
- **Workflow tests and evaluations.** `contains` and `not_contains` searched a redacted 240-character summary that began with the test's own input, so a test could pass on text it had supplied itself, and could not see most of an output. They now search the whole output. A case whose run was still going after the wait was scored as if finished; it now fails as unfinished. Evaluation assertions are scored on the model's answer, not on its redacted copy. This matters for the publish gate, which trusts these results.
- **Dead-letter queue.** A deleted entry came back at the next listing and started its error workflow again. It now stays deleted.
- **Approvals.** The inbox previewed a waiting step from the workflow's newest revision, not the one the run would execute. A preview was replaced whole by `[redacted]` when any part looked like a credential, including the mere name of an environment variable; parts are now redacted one by one. Gates of runs that had ended stayed in the inbox, and denying one rewrote the finished run as failed; cancelling a run now closes its gates.
- **Chat.** A reply between 16 and 32 KiB, or one containing `Bearer ` or a carriage return, was refused by the store after it had been generated, and lost. Replies are now made storable instead. An auto-title made from a message with a line break could never be edited afterwards.
- **Also:** workspace memory updated through `PUT` was written into the default workspace; knowledge redaction left the token after `Bearer` in place and then made the workspace impossible to export; a delegation trace lost its duration and result on refresh; `reddington run` ignored the instance ceilings (`REDDINGTON_MAX_*`); a worker is now named per start (`local-<pid>-<boot>`), since every container start is process 1.
- No workflow schema change. SQLite stays at `user_version` 65 with two additive changes applied on open: a `resume_json` column on `human_tasks` and a `dlq_removed_runs` table. No new dependency.

### Functions in templates, positions in lists and the clock (Phase 62)
- A template token can now take functions, each after a `|`: `{{input.name | trim | upper}}`, `{{input.items | length}}`, `{{input.email | default: "none"}}`, `{{input.total | times: 1.2 | round: 2}}`, `{{input.created | date: "dd/MM/yyyy"}}`. They work wherever templates already did: transform templates, HTTP URL, headers, query and body, notifications, loop templates, cache keys, prompts.
- 33 functions in four groups. Text: `upper`, `lower`, `capitalize`, `trim`, `replace`, `truncate`, `slice`, `split`, `url_encode`, `length`, `default`, `json`. List: `first`, `last`, `join`, `reverse`, `sum`, `min`, `max`, `pluck`, `keys`. Number: `number`, `plus`, `minus`, `times`, `divided_by`, `modulo`, `round`, `floor`, `ceil`, `abs`. Date: `date`, `date_add`. Up to 8 per token.
- `{{$now}}` is this instant (ISO 8601, UTC) and `{{$today}}` the day. `{{input.items.0.name}}` reads an item of a list by its position, counted from 0.
- The **Map Data** picker (`{x}` beside a field) lists the functions by group and the two clock tokens: put the cursor in a `{{field}}` and click a function to add it. The preview now follows what is typed in the field.
- A token whose function is unknown, gets the wrong kind of value or fails (a division by zero, a text that is not a date) is left in the text as it was written, and the preview names it as unresolved. A value shaped like a key is never passed through a function.
- The functions are plain Rust over JSON values: no code is evaluated, whole-number arithmetic is checked for overflow, and every result is bounded (16 KiB of text, 1,000 items).
- The n8n converter writes them: `$json.name.trim().toUpperCase()`, `$json.items.length`, `$json.items[0].name`, `$json.tags.join(", ")`, `.split`, `.replaceAll`, `.first()`, `.last()`, `.sum()`, `$now`, `$now.toFormat("yyyy-MM-dd")`. Arithmetic between fields, other methods and reads of other nodes are still reported.
- Fixed: since the redesign the node editor covered the Map Data picker, which opened behind it and could not be clicked. The picker is now drawn above the editor.
- Fixed: the preflight check named a variable with its functions (`REGION | upper`) as missing.
- Behaviour change: a text that already held a token with a `|` and a function name from the list above (for example an example of another template language inside a prompt) was sent as written and is now worked out. `{{$now}}` and `{{$today}}` were also sent as written before.
- No workflow schema change, no SQLite migration, no new dependency. `GET /api/expressions/functions` lists the functions.

### The n8n converter reads triggers, branches, expressions and data nodes; cron lists and ranges (Phase 61)
- `POST /api/integrations/n8n/convert` (Explorer > Integrations > Convert an n8n workflow) now converts, where it used to leave a placeholder:
  - **Webhook** triggers, with path, method and response mode (`onReceived` → at once, `responseNode` → from a respond step); **Schedule** triggers, as `@every …` or a cron line.
  - **If** as a condition node and **Switch** as a switch node, each output wired to its own branch. A negated test is the same test with its outputs swapped; a `contains` test is a switch with one rule.
  - Expressions that read one field of the current item: `={{ $json.order.id }}` and `=Order {{ $json.id }}` become `{{input.order.id}}`. In a **Set / Edit Fields** node the fixed values stay on a `set` node and each field read from the payload becomes a template step after it.
  - **HTTP Request** with its URL, query, headers and JSON body; **Sort**, **Limit**, **Remove Duplicates**, **Summarize**, **Split Out**, **Filter**, **Date & Time**, **Crypto** (SHA-256/384/512, HMAC, UUID), **Stop and Error** and **Respond to Webhook** as `transform` operations.
  - A **No Operation** node is looked through instead of cutting the flow; what a second trigger started is kept under the one root.
- Every node the converter writes is checked with the validation a saved workflow goes through; what does not pass stays a placeholder with the reason. The report gains `converted` and `placeholders` counts and a `placeholder` flag per node; the workflow's schema is the lowest that holds what was used (26 to 29).
- Never copied from an export: credentials, header values that carry one (`Authorization`, `Cookie`, names with key/token/secret), any value shaped like a key, and an HMAC secret (the step is written with the variable name `N8N_HMAC_KEY` to fill in).
- Not converted, and said so in the report: AI/LangChain nodes, app nodes, JavaScript, expressions that call a function or read another node (`$('Node')`, `$now`, `.length`), conditions with more than one test, Merge and Compare Datasets, Loop Over Items, sub-workflow calls. n8n runs list nodes on the items flowing through a node; here a list lives in one field of the payload, so those steps are written against a field named `items` to point at your list.
- Cron lines accept lists and ranges in every field: `0 9 * * 1-5`, `5 8 * * 1,3`, `0-30/10 6 * * *`, and `7` for Sunday. Names (`MON-FRI`) are still refused. Lines accepted before read as before.
- Checked against 12 example exports from n8n's public documentation (155 nodes): all convert to a valid workflow; 30 nodes are converted, 73 stay placeholders (34 AI nodes, 27 app nodes, the rest code and flow nodes) and 52 notes and no-ops are left out. The examples are not part of this repository.
- The converter reads the JSON of an export; it uses no n8n code. No workflow schema change, no SQLite migration, no new dependency.

### Stopping a run with an error, answering a webhook, and failure reasons (Phase 60)
- `stop_error`, an operation of the `transform` node: the run stops there with the message you wrote (`order {{input.order.id}} has no total`). The step's failure reads `stopped: <message>`, the dead-letter queue shows it, and the workflow's error workflow fires as for any failed run. A stop is never retried, whatever the node's retry policy; the node's "on error: continue" and error branch still apply. In plan mode nothing stops and the plan shows the message.
- `respond`, an operation of the `transform` node: writes the HTTP reply of a webhook — status 200–599, a body from the payload (JSON) or from a template (text, or an HTML page), and up to 16 headers whose values may use `{{input.…}}`. Several respond steps may sit on different branches; the one that runs answers.
- Webhook triggers take **Answer the caller** (`response_mode`): when the run ends with a summary (as before, and the default), at once with `202` and the run's id, or when a respond step finishes with what it wrote. In the last mode the workflow goes on after it has answered, and the trigger's history records the fire when the run ends.
- A transform step that fails now says why: `invalid_output: sort found no list at orders` where it said `invalid_output`. The reason is clipped to 240 characters, and text shaped like a credential never reaches it.
- Safety of replies: `Set-Cookie`, `Content-Type`, `Content-Security-Policy`, `Cache-Control`, connection and proxy headers are refused when the workflow is saved; a header value filled from the payload must be printable ASCII on one line, and a `Location` must be an `http://` or `https://` address, or the step fails. Every response under `/api/webhooks/` is sent with `Content-Security-Policy: sandbox; default-src 'none'; …`, so a page a workflow answers with has an origin of its own and runs no script: it cannot read the Studio's session or call its API as the visitor.
- What the caller sees when there is no answer: the run failed or stopped → `500` `{"code":"run_failed","run_id":…}` without the reason (the reason stays in the Studio); the run ended and no respond step ran → the summary; nothing answered within 20 seconds → `504` with the run's id.
- Workflow schema 29. `stop_error`, `respond` and `response_mode` need `schema_version` 29 and are refused in an older document with the version they need; documents of schema 1–28 are unchanged. No SQLite migration.
- Changed: every response under `/api/webhooks/` carries the sandbox policy above in place of the Studio's own; `GET /api/system/health` reports `schema_version` 29; the text of a failed transform step's `failure` now continues after the code (a client that compared it with `invalid_output` exactly should compare the part before the colon).
- Limits: text, JSON and HTML only (no binary file, no JWT); HTML replies are static (no script, no form); no CORS preflight; a run paused on a human-input step answers `504`; the 20-second wait is fixed.

### Dates, hashes, encodings and two-list operations on the transform node (Phase 59)
- Dates: `date_now`, `date_format`, `date_add` (a negative amount subtracts), `date_diff`, `date_extract` (year, quarter, month, ISO week, day, day of year, weekday, hour, minute, second, millisecond, timestamp) and `date_round` (down, up, nearest; to the second up to the year, weeks from Monday). A date is read from ISO 8601 text or from a number of seconds since 1970 (milliseconds when too large to be seconds) and written as ISO 8601 or with a pattern (`dd/MM/yyyy HH:mm`).
- Hash and encode: `hash` (SHA-256, SHA-384, SHA-512, written as hex or base64; with `key_env` it is an HMAC), `encode` (base64, base64url, hex and URL, each way) and `uuid` (a random version-4 id).
- Two lists: `merge_lists` (append, combine, enrich, keep matches, keep non-matches; rows match on up to eight fields) and `compare_lists` (only in the first, only in the second, the same, different).
- Secrets: `key_env` is the NAME of an environment variable on the server. A value typed there is refused at save, a variable that is not set fails the step rather than signing with an empty key, and the key's value appears in no response, event, audit entry or database file.
- Rules that are fixed: adding months or years keeps the time of day and turns a day the month does not have into its last day; `date_diff` counts whole calendar months and years and may return a fraction for shorter units; something that is not text is hashed as its compact JSON with keys in order; where both lists have a field, a merged row keeps the second list's value; a row without a key field, or with null in it, matches nothing.
- What fails a step instead of writing null: a value that is not a date, a date outside the years 1 to 9999, text that does not decode (or decodes to bytes that are not text), a path that holds no list, and a join that would produce more than 10,000 rows.
- Limits: no time zone database. An offset is fixed (`-03:00`); zone names and daylight saving are not understood, and month and weekday names are English. No MD5 or SHA-1 (the crate has no implementation of them and a new dependency is the owner's decision), no signing with private keys. Lists live inside one payload of at most 64 KiB.
- Workflow schema 28. A document that uses one of these operations must declare `schema_version` 28 and is refused otherwise with the version it needs; documents of schema 1–27 are unchanged. The node editor groups the operations under **Two lists**, **Dates** and **Hash and encode**, shows only the fields the chosen one reads, and raises the document to schema 28. No SQLite migration.
- Changed: `GET /api/system/health` reports `schema_version` 28, and the workflow generator may write schema 28.
- Not included: stop-and-error and respond-to-webhook nodes, expression functions, SQL-style merge.

### Words that contain a key prefix are not secrets (Phase 58)
- Fixed: the shared secret check treated any text containing `sk-` as an API key, so ordinary words did real damage: a transform step fed "a risk-free task-list" failed its run, a chat thread could not be titled "Flask-Login questions", a model reply mentioning `task-1` was not stored, and a knowledge document lost "mask-image" to `[redacted]`. `sk-` now counts only where a key could start: at the start of the text or after a character that is not a letter or digit, and followed by one.
- Fixed: the guardrail node replaced the tail of words such as `risk-assessment` and `framework-agnostic` (its `sk-` and `rk-` prefixes matched inside a word when eight or more characters followed). The same boundary applies to every prefix it knows.
- Unchanged: text with the shape of a key (`sk-…` after a space, quote, `=`, `:` or at the start) is refused or redacted wherever it was before, as are `api_key=`, `authorization:` and `Bearer `.
- Not changed, and worth knowing: a workflow document is not scanned as a whole. A `set` field or an `llm` prompt that holds a literal key is saved as typed, and a run keeps the input it was started with. Keys belong in environment variables named by a credential profile.
- No schema change: SQLite `user_version` stays 65 and workflows stay on schema-27.

### List operations on the transform node (Phase 57)
- The `transform` node gains five operations on a list found at `array_path`: `sort` (by a field or by the items themselves, ascending or descending), `limit` (the first or last N), `dedupe` (by the whole item or by chosen fields; the first of each is kept), `summarize` (count, count_unique, sum, avg, min, max, collect; over the whole list or per `group_by` value) and `split_out` (one row per element of a list field, the other fields repeated).
- The result replaces the list where it was, or goes to `output_field` when one is given. Every list operation adds `transform_count: {"in", "out"}` to the step's output.
- Rules that are fixed: sorting is stable and orders numbers, then text, then booleans, then lists and objects; a missing or null value sorts last in both directions. Groups keep the order of first appearance. Sums and averages count numbers only. A value at `array_path` that is not a list fails the step; an empty list is a list.
- Limits: a workflow step carries one payload of at most 64 KiB, so these work on lists inside that payload, not on streams of items. `limit` keeps at most 10,000; `summarize` takes at most 16 aggregations.
- Workflow schema 27. A document that uses a list operation must declare `schema_version` 27 and is refused otherwise with the version it needs; the older five operations still need 14. The node editor raises the version when a list operation is chosen, and shows only the fields the chosen operation reads. No SQLite migration.
- Fixed: a transform result written under a field named like a node of the same workflow (`output_field: "top"` on a node `top`, or any node id) was dropped from that workflow's second run on, because the expression scope adds each node's last output under its id and was then stripped by name. A key is now stripped only while it still holds what the scope put there.
- Changed: `GET /api/system/health` reports `schema_version` 27, and the workflow generator may write schema 27.
- Not included: date and time, crypto, merge modes, stop-and-error and respond-to-webhook nodes; expression functions.

### Harness sessions in chat (Phase 56)
- A chat thread can talk to a coding harness: a program that speaks the Agent Client Protocol (ACP) on its standard streams. Its text streams into the thread, its tool calls show as pills, and **Stop** ends the turn and keeps what was written.
- What can run is the operator's: a JSON file named by `REDDINGTON_HARNESSES` lists each harness (id, name, absolute command, NAMES of the variables it is given). No API accepts a command. A model provider of kind `acp` points at a harness by id; a harness the file does not define, or whose program is missing, is not offered and runs nothing.
- Every thread has a sandbox of its own (Phase 53): its folder, and on a root server its Linux user and namespaces. `REDDINGTON_HARNESS_REQUIRE` (default `user`) names the lowest isolation accepted, so a server that is not root starts no harness unless the operator sets `none`.
- Every thread has a permission mode for what the harness asks: `plan` refuses, `manual` (default) shows **Allow once / Refuse** in the thread, `auto` lets reading and editing through and asks about the rest, `full_access` allows. A standing grant is never given.
- A harness reply is stripped of terminal codes, of credential-shaped strings and of the values of the variables it was given, and is cut to what a chat message holds.
- API: `GET /api/harnesses`, `GET|PATCH /api/chat/sessions/{id}/harness`, `POST /api/chat/sessions/{id}/harness/permissions/{request_id}`. The stream of `POST /api/chat/sessions/{id}/messages/stream` gains the events `harness`, `session`, `thought`, `tool`, `plan`, `permission`, `permission_resolved` and `notice`.
- Changed: ACP providers are available in direct chat when this server defines their harness (they stay refused in arena, eval suites, compare, crew, router and the workflow model node). A thread accepts one turn at a time for a harness (HTTP 409 otherwise). **+ New Thread** on a workflow that was never saved now opens a model thread instead of failing.
- Not included: a real harness (only a stand-in was run; no Claude Code, Codex or other adapter was installed or tried), Git worktrees per thread, a prompt queue, turns that go on after the browser closes, `/swarm`, compaction, images sent to a harness, a memory limit. The pinned Hermes route and its isolation gate are unchanged. See ADR 0024 and section 13 of `docs/OPERATIONAL_PROTECTION.md`.
- SQLite `user_version` is 65 (`chat_harness_sessions`); workflows stay on `schema-26`.

### GPU rental on the owner's provider account (Phase 55)
- A machine rented by the hour: under Explorer > Integrations > GPU rental the owner describes a provider as three HTTP calls (create, status, destroy), the hourly price seen at the provider, and two ceilings, per session and per calendar month. The API key is the NAME of an environment variable.
- Nothing is rented without a person approving a price card (minutes, price, the most it can cost, the ceilings). An agent can ask (`compute_request`) and sees the price in `compute_hosts`; it cannot rent. An approval above a ceiling, or for a price other than the one shown, is refused.
- The rented machine becomes an ordinary compute session (Phase 54): the same six agent tools work on it. When the session ends, by a person, by time or by idleness, the instance is destroyed; the destroy is asked again until the provider confirms it, also after a restart, and the row says so while it is not confirmed.
- An instance is destroyed without a session when the provider reports a higher price than the one approved, reports an address this server does not connect to, or does not accept SSH within its start allowance.
- API: `/api/compute/providers` (owner), `/api/compute/providers/{id}/quote`, `/api/compute/rentals` (editor).
- Changed: the HTTP helper used by `http`, `web_extract`, `notify` and imported API actions no longer carries a credential header to another origin on a redirect, and no longer follows a redirect to a private or loopback host unless the node allows private hosts.
- Changed: a request that ends a compute session and the janitor no longer stop the same session's jobs at once (the count in the answer could be wrong).
- Not included: a catalogue of providers (the owner writes the manifest from the provider's API documentation; none was tried against a real provider), reading the real bill (costs shown are the declared price times time), a dedicated canvas node. See section 12 of `docs/OPERATIONAL_PROTECTION.md`.
- SQLite `user_version` is 64 (`compute_providers`, `compute_rentals`); workflows stay on `schema-26`.

### Compute hosts over SSH (Phase 54)
- A machine the owner already has (a GPU box, a server) can be registered under Explorer > Integrations > Compute hosts: host, port, user, the NAME of the variable that holds the private key's path, and the host's public key, pinned after a person compares its fingerprint.
- Nothing runs on a host outside a session: a window of time a person opens in the Studio. An agent can ask for one (`compute_request`) and cannot open it. A session ends by a person, by its time, or by idleness, and what it left running on the host is stopped; if the server was down then, the next start does it.
- Six agent tools: `compute_hosts`, `compute_request`, `compute_run` (`full_access` only; `detach` for long jobs), `compute_logs`, `compute_push`, `compute_pull`. API under `/api/compute` (hosts: owner; sessions: editor).
- Uses the system's `ssh` client, with no configuration file, agent, password or forwarding, and only the pinned host key. The Docker image now installs `openssh-client`.
- Changed: sections of the Integrations hub stay open across a reload, and long values wrap inside its rows.
- Not included: a provider account that rents GPUs by the hour (next phase), a dedicated canvas node (agents use the tools), isolation on the remote machine (commands run as the registered user). See section 11 of `docs/OPERATIONAL_PROTECTION.md`.
- SQLite `user_version` is 63 (`compute_hosts`, `compute_sessions`); workflows stay on `schema-26`.

### Agent sandboxes per run (Phase 53)
- An agent's file and shell tools can work in a sandbox of its run instead of the one shared folder: "Tool workspace" in the agent's editor (`"sandbox": "run"`), or `REDDINGTON_SANDBOX_SCOPE=run` for every agent.
- Where the server runs as root, each sandbox has a Linux user of its own (`setpriv`, `no_new_privs`, no capabilities) and, where namespaces are available, its own `/tmp`, process list and optionally no network. `REDDINGTON_SANDBOX_REQUIRE` refuses `shell_run` below a level. Without root a sandbox is a separate folder only.
- A disk allowance per sandbox, removal of idle sandboxes, a list with "Remove" in System Health, and `GET`/`DELETE /api/sandboxes`.
- Changed: the SQLite file is created and reset to mode `0600` at every start, the file vault folder to `0700`; `shell_run` results carry `isolation`.
- Not included: memory limits (no cgroup), kernel-enforced disk quotas, sandboxes for chat threads, the `code` node or MCP servers. See section 10 of `docs/OPERATIONAL_PROTECTION.md`.
- SQLite `user_version` is 62 (`agent_sandboxes`); workflows stay on `schema-26`.

### Parity matrix
- `docs/PARITY_MATRIX.md`: 240 rows comparing Reddington with n8n, Cloudroom and Hermes Agent (43 has, 122 partial, 65 missing, 9 not planned, 1 unverified), with evidence paths and the gaps in a suggested order. Documentation only.

### Run ceilings and the release gate (Phase 52)
- A workflow can set ceilings on what one run may spend: `limits.max_tokens`, `limits.max_cost_usd` and `limits.max_steps`, edited next to the error fallback workflow. The instance can set the same three for every run (`REDDINGTON_RUN_MAX_TOKENS`, `REDDINGTON_RUN_MAX_COST_CENTS`, `REDDINGTON_RUN_MAX_STEPS`); a workflow can lower them, never raise them. All are off by default.
- Every model call a step makes is counted. A call that would pass the token ceiling, or that comes after the cost ceiling was reached, is not sent; the run stops with `run_limit_tokens`, `run_limit_cost` or `run_limit_steps`, is not retried and takes no on-error branch. What sub-workflow runs spend counts against the run that started them. `GET /api/runs/{id}/limits` shows ceilings and spend.
- A published workflow can be held to its tests ("Serve only a revision that passed its tests"): its API, app page and OpenAI-compatible endpoint then run the newest revision whose whole test suite passed, not the newest revision saved. `GET /api/workflows/{id}/release-gate` shows which revision is served and why. Test runs now record the revision they ran.
- Fixed: saving or executing a workflow that was not edited no longer creates a new revision. (The error fallback selector marked every workflow as edited.) A typed version note still saves one.
- SQLite `user_version` is 61 (`run_model_spend`, `published_apps.require_tests`, `workflow_test_runs.revision`); workflows stay on `schema-26`.

### History retention (Phase 51)
- Optional keep times for chat threads (`REDDINGTON_RETAIN_CHAT_DAYS`), traces of what ran (`REDDINGTON_RETAIN_TRACE_DAYS`) and the audit log (`REDDINGTON_RETAIN_AUDIT_DAYS`). Off by default: with none set, nothing expires. Pinned threads, open dead-letter entries and runs are never removed. Every pass that removes something is audited with counts.
- Audit event ids no longer depend on the number of rows in the log.

### Operational protection (Phase 50)
- Security audit of member management, worker streaming and retention, with fixes. Findings, tests, measurements and what is still open: `docs/OPERATIONAL_PROTECTION.md`.
- A sign-in can no longer race a member's removal, role change or token rotation into a live session. Member changes are serialized across the server and `auth-entry --write`, re-check the acting owner under the lock, and are not made unless their audit entry is written. Refused attempts are audited.
- Token streams (run, chat, Arena) end when their session is revoked.
- Live text from worker processes is fenced by attempt: a worker that lost its lease cannot write into the attempt that replaced it. The relay queue, its batches and the server's live text are bounded; a cut-short preview is flagged with a `gap` event and a retried node with `node_begin`. The stored output is never affected.
- Relayed text and expired cache entries are deleted on a timer, also on an idle system and after a restart. Backups carry no relayed text.
- New limits (`REDDINGTON_STREAM_*`, `REDDINGTON_JANITOR_SECS`) and a `protection` section in `/api/system/health`. SQLite `user_version` is 60.
- Measured: streams through worker processes end about 0.25 s sooner; first text arrives 30–60 ms sooner or 16–29 ms later depending on the model's timing; the queue runtime shows no difference outside noise; each process uses about 2 MiB more memory.

### Fixed
- Workflow-mode chat could answer with the user's own prompt when the model node's id sorted before the trigger's. It answers with the node's reply.

### Release readiness (Phase 43)
- Browser audit of the Studio's critical flows (`tests/studio_release_e2e.py`), run in CI.
- Measured runtime figures in `docs/RELEASE_READINESS.md`, with the checklist of what is left before a release.

### Streaming from worker processes (Phase 49)
- With `REDDINGTON_WORKER=external`, model text from `reddington worker` processes now streams to the canvas and chat (SQLite `user_version` 59). Text arrives about 0.2–0.4 s later than with local workers.

### Fixed
- The `+` and the hover actions (run, pin, delete) drawn on a canvas node did nothing on a real mouse click: the node captured the pointer for dragging and the click went to the node instead. They work now; dragging is unchanged.

### Member management (Phase 47)
- Owners change roles, remove members and reload the sign-in file from the Studio, with no restart. `reddington auth-entry <id> <role> --write` appends a new member to the file.

### Headless attachments (Phase 45)
- `reddington run --attach FILE` stores local files in the File Vault and passes them to the run as `input.attachments`.

### Streaming everywhere (Phase 44)
- `agent`, `crew`, `router`, `compare` and `loop` nodes now stream every model call to the canvas, like `llm` nodes, and cancelling a run stops their call in flight.

### Sharing and teams (Phases 41–42)
- **Packages**: export chosen workflows with their sub-workflows, prompts, skills, table schemas and variables as one `.reddington.json` file; import it elsewhere with an assistant that maps its model providers, credential profiles and MCP connectors. No secret values; SHA-256 integrity check. (#211)
- **Optional sign-in with roles**: `owner`, `editor`, `viewer`, off by default. Audit events record who acted. (#210)

### Integrations and channels (Phases 39–40)
- **Channel gateways**: inbound and reply for Telegram, Slack, WhatsApp (Evolution API) and a Discord relay; routine results can be delivered to a channel. (#209)
- **Worker pool**: several queue workers per process (`REDDINGTON_WORKERS`), with heartbeats and recovery of abandoned work. The server now shuts down cleanly on SIGTERM. (#209)
- **Integrations hub**: MCP server catalog, OpenAPI/Swagger/Postman import, credential templates with OAuth2, declarative community plugins, and a best-effort n8n workflow converter. (#208)

### Agents and execution (Phases 35–38)
- **Agent tool loop**: workspace files, shell (off unless allowed), web fetch and MCP tools, with every call recorded; agent memory tools; skills an agent can create, version and roll back. (#207)
- **Sub-workflows run for real** as child runs, and `mcp_tool` nodes call `tools/call` on the configured server. (#206)
- **Token streaming** over SSE in Chat, Arena and `llm` nodes, with cancellation that stops the model call in flight; chat personas and image attachments. (#205)
- **Headless runs**: `reddington run --workflow <file|id>` and a Copy CLI action in the Studio. (#203)
- **Studio redesign**: icon rail, one-line header, wide canvas, node drawer and three-pane node editor. (#204)

### Studio foundations (Phases 1–34)
- Visual graph editor: canvas, inspector, explorer, command palette, sticky notes, groups, inline edge insert, auto-layout, minimap, undo/redo, searchable node palette. (#165–#198)
- The 28 Studio node kinds: `trigger`, `set`, `condition`, `switch`, `wait`, `join`, `batch`, `loop`, `subworkflow`, `http`, `transform`, `code`, `mcp_pure`, `llm`, `agent`, `crew`, `router`, `compare`, `memory`, `checkpoint`, `knowledge`, `human_input`, `guardrail`, `media`, `notify`, `cache`, `web_extract`, `data_table`. Authenticated `mcp_tool` nodes run in operator-approved workflows.
- Model providers classified as `standard` or `abliterated` and `local` or `cloud`, with discovery for Ollama, llama.cpp and OpenAI-compatible endpoints.
- Chat: Canvas / Split / Chat views, persistent threads, forks, exports, side chat.
- Operations: webhooks and schedules, run history and replay, visual run diff, execution profiler, dead-letter queue, approvals inbox, cost and token budgets, system health, audit log.
- Building blocks: prompt library and eval suites, model arena, workflow tests, expression picker, data pinning, workflow versions, workspace variables, data tables, file vault, knowledge base, credential profiles, workspace bundles, published APIs and standalone apps.
- Secrets: only environment variable names are stored; values are read at run time and kept out of SQLite, workflow JSON, logs, traces and exports.

### Known limits
- OAuth2 tokens are held in memory and are lost on restart.
- Community plugins are declarative (HTTP and MCP operations); WASM adapters are not implemented.
- Channel gateways handle text only and were tested against local stand-in servers, not the real services.
- Discord has no native inbound; it needs a relay bot.
- Packages are integrity-checked but not signed.
- ACP providers are not available in direct chat.
- New members are created with the CLI on the server's machine (no token travels over HTTP); roles are per instance, not per workspace.

- Phase 127: explicit independent ACP child threads, bounded to eight per root; no permission or transcript inheritance and no automatic turns (existing schema and SQLite version unchanged).

- Phase 128: `if_equal` conditional template function with strict scalar equality and two literal outcomes; available in workflow and linked chat; no schema or SQLite change.

- Phase 129: guard expression arguments, object keys and intermediate values against credential-shaped data; mask literal secret-shaped expression tokens in output and preview metadata. No schema/database change.

- Phase 130: refuse credential-shaped expression tokens before persisting a new SQLite workflow revision; existing document reads and schemas unchanged.

- Phase 131: refuse symbolic aliases to private session directories in agent file-tool path resolution; ordinary aliases inside the workspace remain supported. No schema/database change.

- Phase 132: check ownership of both lexical and resolved path chains for dedicated-UID sandboxes and refuse alias targets with multiple hard links; allow new paths only below owned ancestors. No schema/database change.

- Phase 133: add allow-listed read-only `fs_search` for bounded case-sensitive literal matching in one UTF-8 file; return line numbers and truncation rather than excerpts. No schema/database change.

- Phase 134: allow-listed `fs_patch` performs one unambiguous exact literal replacement in an existing bounded text file; refuse missing, overlapping, ambiguous or credential-shaped patches. No schema/database change.

- Phase 135: resolve cache-specific trigger aliases in one interpolation pass, preventing trigger data from being parsed as an expression. No schema/database change.

- Phase 136: reject credential-shaped cache fallback values and lookup keys; refuse contaminated cache hits and mask matching historical cache responses without silently deleting rows. No schema/database change.

- Phase 137: allow an editor to explicitly send one prompt to selected existing ACP children, with independently admitted background turns and per-child receipts. Preserve each child's permission mode and budget. No schema/database change.

- Phase 138: bound native directory inspection, omit inaccessible paths from listings, and enforce the actual file-read byte bound. No schema/database change.

- Phase 139: check opened file type and mode before native writes, enforce final text append size, and refuse credential-shaped combined text or multiply linked files. No schema/database change.

- Phase 140: bound the local reads and writes of native SSH compute transfers and refuse observed non-regular, multiply linked or special-mode local files. No schema/database change.

- Phase 141: remove credential-shaped JSON keys and their values from shared redaction paths; preserve clean keys and redact native agent tool results before clipping. No schema/database change.

- Phase 142: confirmed, undoable deletion of selected ordinary linear chains in the existing canvas, with port-preserving reconnection. No schema/database change.

- Phase 143: add opt-in native `session_search` for bounded literal title matches in chats linked to the executing workflow and workspace only. No schema/database change.

- Phase 144: ensure linked workflow chats and their forks have matching workspaces, and refuse historical mismatches at turn admission and workflow submission. No schema/database change.

- Phase 145: guard routine and workflow workspace consistency before creating, updating, planning or executing a routine, including legacy scheduled and webhook dispatch. No schema/database change.

- Phase 146: allow single-quoted and restricted literal/folded SKILL.md description scalars while preserving preview, disabled import and tool isolation. No schema/database change.

- Phase 147: scope all runtime cache key/value templates to the executing run instead of the editor preview's historical fallback. No schema/database change.

- Phase 148: restrict HTTP and web extraction templates to their executing run; settle extraction using the request actually prepared. No schema/database change.

- Phase 149: isolate router and crew task interpolation to the executing run and retain the actual crew task in its trace. No schema/database change.

- Phase 156-R: make agent and compare prompt interpolation run-local and single-pass, retaining received data as literal text and preventing a second rendering in agent candidates. No schema/database change.

- Phase 157-R: scope runtime data-table record templates, auto-create seeds and filters to the executing run. Explicit previews are unchanged; no schema or migration.

- Phase 158-R: separate configured LLM prompt expressions from received data and use the executing run for actual claims. No schema/database change.

- Phase 159-R: preserve received knowledge document content literally unless an explicit content template is configured; apply the same rule to plan mode. No schema/database change.

- Phase 160-R: fix timing sensitivity in the existing permission-mode smoke and add Python regressions for its polling deadline and terminal failure. No product or schema change.

- Phase 161-R: constrain explicit node references to the present node map, retaining ordinary input paths and legacy standalone templates. No schema/database change.

- Phase 162-R: reject mixed-workspace expression previews and upstream fields; infer the saved workflow's workspace and preserve unsaved previews. No schema/database change.

- Phase 163-R: allow scalar input field operands in `if_equal`, with strict equality, all-branch credential checks, sensitive path refusal and literal returned data. No schema/database change.

- Phase 164-R: copy/paste of a bounded connected Set/Wait chain in the same workspace, without pins and with new IDs, separate branch and one undo. No schema/database/dependency change.

- Phase 165-R: duplicate a selected bounded Set/Wait chain on a separate branch from its original predecessor, with fresh IDs, no pins, unchanged clipboards, and one undo. No schema or database change.

- Phase 166-R: Shift+mouse-drag on blank canvas selects node centers within a viewport-clipped rectangle, with cancellation and unchanged pan/zoom/group actions. Selection stays out of the workflow document. No schema or database change.

- Phase 166-R gate repair: claim a newly approved rental under the store lock, detach accepted admission from the HTTP caller, and re-read the current rental before the janitor recovers a pending creation. Preserve the distinction between a definite refusal and an unconfirmed create. Regression uses the existing simulated GPU provider; no real rental, schema, dependency or budget change.

- Phase 167-R: refuse long credential-shaped `sk-` provider-key literals in any new workflow-revision string or object key, including nested Set fields and direct model prompts. Keep the existing expression fence, allow short examples and ordinary authorization documentation, and do not change raw run admission or historical revisions. No dependency, schema or database change.

- Phase 168-R: individual and group canvas copies retain configuration but discard observed pins. Bound node clipboard configuration to 128 KiB and refuse long provider-key-shaped literals. Normalize accessed legacy single-node clipboard entries before paste; discard an unsafe entry without graph mutation. No schema or database change.

### Phase 169-R — Preserve operator DLQ decisions during replay settlement

Successful replay settlement now conditionally updates only an existing non-dismissed entry. A later operator dismissal (including its timestamp) or deletion remains authoritative, while the successful run itself still returns success. The SQLite update is conditional at write time, including when another process operates on the same database. This is not cancellation, replay deduplication or durable settlement after restart. Unit coverage exercises normal settlement, dismissal and deletion; a real-server smoke gates a replay using a local HTTP stand-in and exercises the concurrent operator actions through the existing APIs. No schema, dependency or migration.

### Phase 170-R — Atomic skill rollback

The shared rollback path used by the operator API and agent tool reads the selected version, updates validated skill content while preserving current activation in SQL, and records and reads the new version inside a single write transaction. A rejected history insert therefore leaves both skill content and history unchanged. Unit and real-server regression coverage inject a failed history write before allowing a successful restore, check the disabled state and verify the exact history snapshot after restart. Other skill create/edit and standalone snapshot paths are not changed by this phase. No schema, dependency or migration.

### Phase 171-R — Atomic recorded skill creates and edits

The Studio create and legacy full PUT APIs, content editor, portable import and agent skill create/update use write-transaction helpers to persist validated content and history together. The standalone snapshot reads its source and resulting record within its write transaction. Agent edits preserve activation at write time; the legacy full PUT still explicitly sets its enabled field and the content-only editor still preserves activation. Low-level unrecorded registry calls remain available to internal callers. Unit coverage injects denied history writes in the agent tool path; a real-server smoke exercises failed create, failed full and content-only edits, successful retries and exact persisted snapshots after restart. No schema, dependency or migration.
