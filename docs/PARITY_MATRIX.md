# Parity matrix: Reddington against n8n, Cloudroom and Hermes Agent

Date: 2026-12-26.

This file lists, capability by capability, what Reddington has, has in part, or lacks compared with three other products. It is the checklist for choosing the next implementation phases. It is a reading of documentation and source code, not a test of the other products: nothing from them was run.

**Sources**

| Product | Source read | Licence |
| --- | --- | --- |
| Reddington | `consolidate/v0.1-editor` with Phase 52 (`src/run_limits.rs`, `src/release_gate.rs`), read on 2026-12-26. Docs first, then confirmed in `src/`, `web/`, `integrations/`, `studio/`. | Apache-2.0 |
| n8n | Docs `n8n-io/n8n-docs` commit `10be55e99d76e03522f83ffc954157ffccc6e935` (2026-12-24); code `n8n-io/n8n` commit `9afb6e50e2a942f10a6cd2a9fb1f402a9c0e50fd` (2026-12-26, `nodes-base` and `nodes-langchain` 3.8.0), listings and manifests only. | Sustainable Use License plus n8n Enterprise License (not open source) |
| Cloudroom | Shallow clone of `davidondrej/cloudroom`, commit `ee5d48a` (`ee5d48a48a3347e2b2286213b70b103feb4f4066` in its packed refs), 2026-12-25: `README.md`, `core/docs/`, `gui/docs/`, `skills/`, plugin descriptions in `gui/plugins/*/package.json`. | Apache-2.0 |
| Hermes Agent | `NousResearch/hermes-agent` commit `ce8adb94fa40ae36516894217f7359e12476a193` (2026-12-26), package 1.0.6: README, `SECURITY.md`, English docs. | MIT |

**Status legend**

| Status | Meaning |
| --- | --- |
| Has | Reddington does this; the Evidence column names the file that shows it. |
| Partial | Something real exists but covers less than the other product; the note says what is missing. |
| Missing | Searched and found nothing. Search terms are given where the absence is not obvious. |
| Not planned | Excluded by the owner or not reproducible in a self-hosted binary without recurring cost: a hosted cloud sold to others with credits and billing, automatic switch to another paid account, purely cosmetic items. |
| Unverified | Not established either way; the note says what was looked at. |

`[paid in n8n]` marks capabilities that n8n's docs tie to a paid plan or edition. Paths are relative to the repository root. A dash means there is no evidence to cite.

## Summary

| Product | Rows | Has | Partial | Missing | Not planned | Unverified |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| n8n | 92 | 26 | 54 | 9 | 3 | 0 |
| Cloudroom | 59 | 7 | 32 | 16 | 4 | 0 |
| Hermes Agent | 90 | 22 | 41 | 24 | 2 | 1 |
| Total | 241 | 55 | 127 | 49 | 9 | 1 |

Rows group related capabilities, so the counts weigh rows, not effort: one `Missing` row can be a desktop app and one `Has` row a single node. A `Has` row means the capability exists in Reddington, not that it was tested against the other product's behaviour.

## n8n

### 1. Editor and canvas

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Canvas editor, nodes panel, command bar and shortcuts | Has | `web/editor.js`, `web/node-palette.js`, `web/command-palette.js` | Auto-Layout stands in for "Tidy up" |
| Node controls: run, pin, delete, rename, duplicate, copy, deactivate, select all | Partial | `web/n8n-shell.js`, `web/editor.js`, `src/workflow_disabled.rs`, `src/workflow_stop_after.rs` | Hover actions are run, pin, deactivate, delete; Phase 82: **Execute step** runs up to that node (`stop_after`); Phase 238 adds a separate action to reuse compatible pure inputs; Phase 77: deactivate (`D`, schema 31, skipped by the run), duplicate (`Ctrl/Cmd+D`), copy and paste of one node, also across workflows; Phase 94: multi-select with modifier click, select all, group movement and undo; Phase 142 removes selected ordinary linear chains with confirmation and undo, exactly reconnecting the retained endpoints; Phase 164-R copies and pastes a bounded connected Set/Wait chain within one workspace without pins, with fresh IDs and one undo; Phase 165-R duplicates such a chain on a separate branch without replacing the clipboard; Phase 166-R selects node centers within a mouse Shift+drag rectangle on blank canvas; Phase 168-R removes observed pins from all copied nodes and refuses long provider-key-shaped clipboard configurations, normalizing accessed legacy entries; arbitrary group copy/duplication, arbitrary structural deletion and group-to-subworkflow not implemented; a copy is always connected |
| Per-node settings: Retry On Fail, On Error, Always Output Data, Execute Once, notes | Partial | `src/workflow_resilience.rs`, `src/workflow_items.rs`, `src/workflow_node_notes.rs`, `src/n8n_convert.rs`, `web/editor.js`, `tests/studio_phase215_item_transforms_smoke.py` | Bounded retries, node notes and stop/continue/error routes. Item-mode workflows support Execute Once and Always Output Data in Canvas and workflow Chat. Direct trigger, Set, condition and eligible HTTP GET graphs keep their item switches in a Plan, with explicit publication before execution. The converter preserves directly mapped error routes and compatible Set/Template expansions. Phase 215 extends the runtime settings to eight local Transform operations. Phase 217 adds per-item routes for a Switch configured in the Studio. Phase 218 preserves all items when an action is deactivated. Phase 220 retains Execute Once for compatible strict, first-match Switch imports. Phase 222 adds editable empty output routing and input links, unmatched item handling, and an explicit Switch error edge. Always Output Data in a Switch import still requires review. Phase 223 fences replay after a confirmed or indeterminate effect in an interrupted batch. Phase 227 applies item settings and lineage across durable waits. Unadapted node types and unsupported error mappings require review. |
| Sticky notes and canvas groups | Has | `web/canvas-annotations.js`, `web/canvas-groups.js`, `src/workflow_groups.rs`, `tests/studio_phase29_api_smoke.py`, `tests/studio_phase195_markdown_sticky_notes_smoke.py` | Notes support eight colors and a safe Markdown subset in the shared Canvas and Chat editor. Phase 251 adds saved group descriptions and collapse controls in Canvas and Split, with visible boundary edges and the original executable graph. |
| Auto-save drafts; publish and unpublish | Has | `src/workflow_drafts.rs`, `src/studio_triggers.rs`, `tests/studio_phase237_workflow_drafts_smoke.py` | Phase 237 auto-saves private editor drafts without making a revision. The Studio can reopen a draft after restart, explicitly publish the saved revision for live triggers, and unpublish it. Concurrent draft edits use generation checks. A newer saved revision does not update an existing trigger publication. [Integrated qualification](https://github.com/gasparcsneto/Reddington/pull/428#issuecomment-8236617679) |
| Named versions `[paid in n8n]` and workflow history | Has | `src/workflow_versions.rs`, `web/workflow-history.js` | List, diff, restore, note per revision; no "clone to new workflow" |
| Workflow reviews before publish `[paid in n8n]` | Missing | — | The release gate checks tests, not a human review |
| Expressions, helper methods (JavaScript, Luxon, JMESPath) and the data mapping UI | Partial | `src/studio_expressions.rs`, `web/expression-picker.js` | Path templates (`{{input.x}}`, `{{vars.X}}`, `{{$node.id.field}}`, list positions, `{{$now}}`) with 38 fixed functions after a `\|` (Phase 62: text, list, number, date; Phase 83: `date_in` and `date_add` in a time zone, `src/expression_filters.rs`); Phase 105: binary arithmetic with numeric `input.path` as second operand; Phase 128: `if_equal` chooses between scalar literals using exact JSON equality; Phase 163-R: the comparison and either result can read a scalar `input.path` once, except sensitive key names; Phase 129: credential-shape checks on literals and intermediate values (`src/expression_filters.rs`, `src/studio_expressions.rs`); Phase 130: reject credential-shaped expression tokens on new revision writes (`src/sqlite.rs`, `src/workspace_vars.rs`); Phase 161-R: explicit `$node` references use only the present node map instead of same-named input fields; Phase 162-R: expression preview and upstream data mapping reject a mismatched workflow/workspace and infer the saved workflow's workspace when omitted; Phase 224 adds bounded text operands, sensitive-path checks across mapped operands and signed division overflow protection. Phase 228 expands mapped arguments to scalar defaults, integer limits, dates and exact list fields and adds three boolean helpers. Phase 256 adds bounded JMESPath selectors, projections and literal equality filters to mapped expressions in Canvas, preview and workflow Chat (`src/jmespath_query.rs`, `tests/studio_phase256_jmespath_smoke.py`). Broader JMESPath, arbitrary field expressions, JavaScript and Luxon remain open; Phase 109 supports click and drag in the Map Data picker. Phase 232 adds real upstream references in the inspector Schema and Table views and bounded, redacted JSON previews (`web/n8n-shell.js`, `tests/studio_phase232_input_mapping_smoke.py`) |
| Data pinning and mocking | Has | `src/workflow_pin.rs`, `web/node-pinning.js` | |
| Manual, partial and production executions | Partial | `src/workflow_stop_after.rs`, `src/workflow_partial_run.rs`, `tests/studio_phase238_partial_run_smoke.py`, `tests/studio_phase242_routed_partial_runs_smoke.py`, `tests/studio_phase245_partial_joins_smoke.py` | Execute step runs the selected step and its prerequisites. Phase 238 shows reusable inputs, prerequisites to recalculate and blocked paths in Canvas and workflow Chat. Phase 242 restores the selected route of a compatible scalar Condition or Switch with one input. Phase 245 supports scalar joins with named inputs, including branches proven skipped and the declared order of a first-produced join. Item batches remain excluded. Phase 260 binds the Studio and workflow Chat to the same persisted run diagnostic and supports observing or resuming its timed wait in the original workspace. |
| Executions lists with filters | Partial | `src/studio_triggers.rs`, `src/run_history_ops.rs`, `tests/studio_phase240_history_operations_smoke.py` | Filters: workspace, status, trigger type; Phase 160: applied by the database (they used to reach only the newest runs), plus workflow, start time (`started_after`, `started_before`) and pages (`before`), with the same controls in the run history drawer; Phase 176: one call replays up to 50 runs (`POST /api/runs/replay`), each on its own, and the drawer has **Replay failed runs shown**; Phase 234 filters custom execution metadata by exact key and value; Phase 240 adds private saved filters and owner-confirmed removal and replay across matching pages. Removal retains operational receipts. Phase 250 allows bounded sequential template loops at the saved revision and checks each source for pending, uncertain or confirmed outbound effects in the admission transaction. Parallel loops, external actions and other unsupported graphs keep their individual replay paths. Phase 260 adds the scoped diagnostic and a single-intent, persisted replay action for local effect-free graphs. The action uses the saved revision and input, and refuses unreconciled receipts. |
| Retry a failed execution from saved state; debug it in the editor | Has | `src/studio_dlq.rs`, `src/run_timeline.rs` | Dead-letter replay from the failed node; replay scrubber with "Pin Step Output"  Phase 169-R preserves later operator dismissal/deletion when an admitted replay succeeds; settlement does not cancel the replay or survive a server restart. Phase 203 lets instance owners inspect read-only HTTP and MCP receipt metadata in Canvas replay and workflow Chat, filtered to the current workspace. |
| Custom execution data, execution annotations, time saved | Has | `src/run_annotations.rs`, `web/run-annotations.js`, `tests/studio_phase234_run_metadata_smoke.py` | Phase 192: add a rating, tags and a note in run history or a workflow chat reply with a recorded run. Filter by rating and tag. Phase 234 adds editor-authored metadata with exact filters and an optional manual duration baseline compared with successful elapsed time. Pinned workflow settings can capture allowed scalar outputs from completed nodes when a run ends and set a default baseline |
| Workflow settings (error workflow, timezone, save options, timeout, order) | Partial | `src/model.rs`, `src/run_limits.rs`, `src/workflow_zone.rs`, `src/workflow_run_keep.rs`, `tests/studio_phase168_workflow_time_zone_smoke.py` | Error workflow and run ceilings; Phase 108: `run_keep` per workflow, minutes a run keeps its data after success and after failure (the run stays listed); Phase 103: a time ceiling per workflow (`limits.max_seconds`) and for every run; Phase 168: one `time_zone` per workflow (`src/workflow_zone.rs`) that its schedules, `$now`/`$today` and its date steps follow where they name none; execution order has nothing to switch (there is one order); Phase 180: a count of runs that keep their data, per workflow and outcome (`run_keep.success_count`, `run_keep.failure_count`); keep times and counts are per outcome with one minute or one run as the least, and there is no setting for runs started by hand |
| Tags, folders, favorites; convert selection to sub-workflow; canvas-only mode | Partial | `web/workflow-favorites.js`, `web/visual-explorer.js`, `tests/studio_phase199_workflow_favorites_smoke.py` | Browser-local workflow favorites in Explorer, canvas library and Chat picker. Workflow tags, folders, conversion and canvas-only mode remain missing |
| Templates; JSON export/import; import from URL | Partial | `src/workflow_resilience_api.rs`, `web/workflow-templates.js` | Built-in gallery and file export/import; Phase 90 research templates fetch the supplied URL and call the configured router (`src/workflow_web_extract.rs`, `src/workflow_data_table.rs`); Phase 165: a workflow document fetched from an address to read before importing (`POST /api/workflows/fetch-url`, the same host policy as `web_extract`, 256 KiB, no credential); no custom library, no import in one step, no address behind a sign-in |
| Packages for moving workflows between instances | Has | `src/studio_packages.rs`, `src/workspace_tables.rs` | `.reddington.json`, hash-checked, providers remapped on import; new table definitions and aggregate capacity rehearsed before writes (Phase 89), not transactional |
| AI Workflow Builder | Has | `src/workflow_generate.rs` | Replace or patch from a prompt; offline planner as fallback |
| n8n Assistant (edits, tests, troubleshoots) and self-healing workflows | Partial | `src/workflow_generate.rs` | Generation only; nothing runs tests or proposes fixes for failed runs |
| Ask n8n AI `[cloud]` | Not planned | — | Cloud-only and no longer developed |
| Insights | Has | `src/studio_analytics.rs` | Runs, failures, durations, cost |

### 2. Flow logic and core nodes

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Manual, Schedule and Webhook triggers; error workflow | Has | `src/studio_triggers.rs`, `src/studio_dlq.rs` | `error_workflow_id` with a recursion guard |
| Form Trigger and n8n Form (hosted multi-step forms) | Partial | `src/published_apps.rs`, `src/published_forms.rs`, `src/workflow_human_input.rs`, `web/app-runner.js` | Form app and in-run form (text, textarea, select, boolean; Phase 174: number, date and e-mail); Phase 174 converts a Wait on a form and a Form page to `human_input` nodes. Phase 241 adds validated pages before workflow admission and time-of-day fields. In-run forms are answered in the Studio. Pages do not continue an already-running workflow, and there is no file or password field. |
| Chat Trigger (hosted and embeddable chat) | Partial | `src/published_apps_api.rs`, `web/app-runner.js` | Hosted `/app/{slug}` chat, which since Phase 169 shows the answer while it is written (when the workflow ends in one `llm` node); no embeddable widget, no chat history kept by the server for the page |
| Other triggers: IMAP, RSS, SSE, Local File, instance events | Missing | — | Searched `imap`, `rss` |
| If, Switch, Loop Over Items, Execute Sub-workflow | Has | `src/workflow_conditions.rs`, `src/workflow_switch.rs`, `src/workflow_loop.rs`, `src/workflow_subworkflow.rs` | Loop capped at 100 items; child runs up to depth 8. If: 15 comparisons and AND / OR over up to 16 tests since Phase 80 (whole numbers, no regular expressions, no nested groups) |
| Merge (append, combine, SQL) and Wait (time, webhook, form) | Partial | `src/workflow_join.rs`, `src/workflow_transform.rs`, `src/workflow_wait.rs`, `src/workflow_transform/sql.rs`, `src/workflow_human_input.rs`, `src/workflow_wait_webhook.rs` | Named fan-in of branches; Phase 59: `merge_lists` on two lists in one payload (append, combine, enrich, keep matches, keep non-matches); Phase 225 supports both arrays inside each item and bounds the result while building it. Phase 233 adds bounded read-only SQL over the two item-local JSON lists; timed wait up to 24 h; a wait for a form is the `human_input` node (Phase 174: an n8n Wait on a form is converted into one); Phase 175: a wait is ended early by `POST /api/runs/{id}/waits/{node_id}/resume`, which hands its body on, and an n8n Wait on a webhook is converted into one; Phase 226 adds a durable wait without a node deadline using the existing editor route. Phase 227 applies the same timed and editor-resumed waits to item batches. Phase 236 adds an opt-in local resume address with a one-time, expiring and revocable credential scoped to the run, step and workspace. A callback returns HTTP 204 by default. Phase 239 adds absolute UTC waits and a deadline for editor or webhook signals. A callback cannot win against a due deadline, and the run records which path resumed it. Phase 244 adds persistent form deadlines and configurable fixed JSON acknowledgements for local callbacks. Remotely hosted resume addresses and the source response settings remain open, including webhook replies produced by downstream workflow steps. |
| Compare Datasets, Stop And Error, Respond to Webhook | Partial | `src/workflow_transform.rs`, `src/webhook_response.rs` | As `transform` operations: `compare_lists` (Phase 59), `stop_error` with a message and `respond` with status, headers, JSON, text, a page without scripts or a redirect (Phase 60), or a file of the File Vault, by id, as a download or shown in place for images, PDF and plain text (Phase 182). n8n answers with binary data carried by the item; here the saved workflow names the file by its id, and a file the run made or looked up cannot be answered with. No JWT response, no error object |
| Data transformation nodes (21) | Partial | `src/workflow_transform.rs` | set, pick, rename, template, filter, merge; Phase 57 (schema 27): sort, limit, dedupe (remove duplicates), summarize (also covers aggregate) and split out, on a list inside the step's one payload (64 KiB), not on a stream of items; Phase 59 (schema 28): date and time (fixed offsets; zone names since Phase 79, calendar month/year differences in named zones since Phase 108), hash and HMAC with SHA-2 (no MD5/SHA-1), base64/hex/URL encodings, uuid; no JWT, HTML, XML, private-key signing |
| File nodes (convert, extract, disk, compression, image edit, FTP) | Partial | `src/workflow_media.rs`, `src/workspace_files.rs` | Text/table extraction and header-checked raster attachment preparation from vault files (10 MB); inline media test extraction without storing a file (Phase 93); no full image decoder or inference in the media step |
| HTTP Request | Partial | `src/workflow_http.rs`, `src/curl_import.rs` | 5 methods, JSON or text body; Phase 101: "Import cURL" fills the node from a pasted command and leaves its credentials out by name; Phase 104 (`src/http_pagination.rs`): pagination by page number, offset, cursor, next address or `Link` header, one list of items in the step's output; Phase 154: `body_form` (urlencoded, values encoded after templating) and `body_multipart` (texts and File Vault files of the workflow's workspace, up to 4 files and 10 MiB); Phase 155: `response_file` keeps a download (up to 10 MiB) as a File Vault file and hands on its `file_id`; Phase 148 prepares runtime URLs, headers, bodies and parts in their own run scope; Phase 202 uses shared durable receipts for mutating requests and each paginated POST page; Phase 212: ordered item-mode GET reads with one timeout budget and worker cancellation. Phase 214: a mutating first item uses the approval and dispatch receipt at position one. Phase 216 qualifies cancellation, worker restart, acknowledged output overflow, and a run deadline below the HTTP timeout for that first item. Phase 219 supports an explicit ceiling on sequential item mutations with a receipt per position. Item-mode pagination and saved responses, OAuth1 and paging by a value in the body remain gaps |
| Send Email node | Partial | `src/notify_email.rs`, `src/notify_receipts.rs`, `integrations/smtp_send.py` | Phase 158: the notify node's `email` channel sends plain text over SMTP (TLS or STARTTLS, account from an environment variable). A message whose answer was lost is not sent again by a retry or a restart; a person settles it. Phase 171: Cc, Bcc and Reply-To (ten addresses in all), and the converter turns n8n's `emailSend` node into such a node, as a dry run (`src/n8n_convert.rs`). No HTML, attachments, display names or OAuth2; no "send and wait"; not checked against a real mail server |
| GraphQL, RSS Read, SSH, Git, LDAP, Execute Command nodes | Partial | `src/workflow_web_extract.rs`, `tests/studio_phase197_rss_read_smoke.py` | Phase 197: Web Extract and the agent's `web_fetch` read RSS or Atom. No RSS trigger, GraphQL, SSH, Git, LDAP, or Execute Command node |
| Code node (JavaScript and Python, per-item mode) | Partial | `src/workflow_code.rs`, `src/workflow_items.rs` | Python sandbox, 7 allowed imports, 5 s cap. Code can transform an item batch and record source links. JavaScript and a separate execution of the script for each item remain pending. |
| Webhook and Schedule options | Partial | `src/studio_triggers_api.rs`, `src/workflow_schedule.rs` | Webhook: 5 methods, shared-secret or bearer; Phase 60: answers when the run ends, at once, or from a `respond` step; Phase 76 (`src/webhook_options.rs`): Basic and JWT (HS256) sign-in, allowed addresses, allowed browser origins with preflight, raw text body; Phase 153 (`src/webhook_listen.rs`): a test URL that takes one call while an editor listens, also on a paused trigger, and shows what arrived; Phase 156 (`src/webhook_files.rs`): a form with files or a body that is one file, stored in the File Vault (needs a secret or an address list; 4 files of 10 MiB a call); Phase 164: callers that sign the body (`auth: signature`, HMAC-SHA256 as hex or base64 in `X-Hub-Signature-256` or a named header); Phase 166: a time signed with the body in Stripe's or Slack's form (`signature_time`), refused more than five minutes from the server's clock; no other timestamped scheme, no delivery id remembered; no JWT signed with a key pair, no anonymous uploads. Schedule: 5-field cron with lists and ranges (Phase 61); Phase 78: month and weekday names, `@hourly` to `@yearly`, and a time zone before a cron line (`TZ=America/Sao_Paulo`, read from the system's zone database, or a fixed offset), following the clock through daylight-time changes; Phase 181: a line of six fields begins with the seconds (`30 0 9 * * *`), looked for once a second; Phase 235 adds bounded years and calendar operators `L`, `W`, `#` and `?`, preserving the existing time zone and daylight-saving rules |
| Node versioning | Partial | `src/model.rs`, `web/editor.js`, `tests/studio_phase229_node_versions_smoke.py` | Phase 229 adds optional per-node pins in schema 32, validation by kind, and stable revision and replay behavior. Wait has two versions. Other kinds use version 1. Source type-version mappings during import and migrations for further node versions remain open |
| Custom API calls with a stored credential; risky nodes off by default | Has | `src/credential_profiles.rs`, `src/agent_tools.rs` | Shell and stdio MCP need explicit env flags |

### 3. Triggers and execution model

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Polling and persistent-connection triggers; auto-unpublish after crashes; multi-main high availability and S3/Azure storage `[paid in n8n]` | Missing | — | |
| Queue mode (Redis, workers, PostgreSQL) | Partial | `src/queue_workers.rs` | Worker pool and `reddington worker` processes over one SQLite file; one host |
| Worker concurrency; durable scheduler | Has | `src/queue_workers.rs`, `src/workflow_schedule.rs` | `REDDINGTON_WORKERS` 1–16; misfire policy skip or coalesce |
| Timeouts; choice of saved executions; pruning | Partial | `src/run_cli.rs`, `src/history_retention.rs` | Per-node timeouts and CLI `--timeout`; Phase 108: a workflow chooses how long its successful and its failed runs keep their data (`run_keep`); Phase 103: workflow timeout as `limits.max_seconds` (`src/run_limits.rs`), waits included; keep times for chat, traces, audit; Phase 100: `REDDINGTON_RETAIN_RUN_DAYS` removes the input and outputs of ended runs past their age (`src/run_expiry.rs`; the run stays listed, off by default); Phase 105: `REDDINGTON_RETAIN_RUN_COUNT` does the same for runs over a count of the newest; Phase 180: a count per workflow and outcome (`run_keep.success_count`, `run_keep.failure_count`, `src/workflow_run_keep.rs`, `tests/studio_phase180_run_keep_count_smoke.py`): the newest runs of the workflow that ended that way, that many, keep their content; no "do not save" (a run is always listed, and one minute or one run is the least a workflow can ask for), no setting for runs started by hand |
| Streaming responses | Partial | `src/token_streams.rs`, `src/answer_stream.rs`, `src/published_apps_api.rs`, `tests/studio_phase169_published_stream_smoke.py` | SSE in Studio and chat; `stream: true` on the OpenAI-compatible endpoints (Phases 102 and 151); Phase 169: `POST /api/run/{slug}` with `Accept: text/event-stream` and a webhook with `response_mode: "stream"` answer as server-sent events. Text is sent while it is written only when the workflow ends in one `llm` node; an `agent` node's answer, and every other shape, arrives in one piece when the run ends, and no step or tool events are streamed to the caller |
| Task runners (isolated code execution) | Partial | `studio/code_sandbox.py` | AST-checked Python child with a timeout; not an OS sandbox |
| Execution limits per period `[paid in n8n]` | Has | `src/run_month.rs`, `src/run_limits.rs`, `src/studio_budget.rs` | Phase 184: a workspace may set how many runs it starts in a calendar month (UTC), every run but a sub-workflow's counted; one past it fails before its first step. The month is the only period, and there is no number per workflow or person. Per-run ceilings are enforced; Phase 162: a workspace's monthly limit can be set to stop model calls (`enforce`, off by default), held against what its workflows' steps spent in the calendar month, whenever their runs began, not covering chat, Arena or harness sessions |
| Redaction of execution data `[paid in n8n]` | Partial | `src/workflow_guardrail.rs` | Secret patterns are redacted; no switch that hides all input/output |

### 4. AI features

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| AI Agent node; Model Selector | Has | `src/agent_runtime.rs`, `src/workflow_router.rs` | Tool loop, structured output, streaming; router with fallback chain; Phase 149 scopes router prompt expressions to their executing run; Phase 156-R scopes agent and compare prompts and prevents reinterpreting input text as a new template (`src/agent_profiles.rs`, `src/workflow_compare.rs`); Phase 158-R scopes direct LLM templates to their executing run and keeps prompt-path/media data literal (`src/workflow_model.rs`) |
| Chains and task nodes (Q&A, summarize, extract, classify) | Partial | `src/workflow_model.rs`, `src/workflow_output_schema.rs` | Built from `llm` + `output_schema` + `knowledge`; no dedicated nodes |
| Chat model providers (21 native) | Partial | `src/model_providers.rs` | llama.cpp, any OpenAI-compatible endpoint, ACP; no native Anthropic, Gemini, Bedrock, Vertex |
| Vendor action nodes (image, audio, files) | Missing | — | |
| Memory sub-nodes (window, Postgres, Redis, others) | Partial | `src/agent_memory.rs`, `src/studio_chat.rs` | SQLite only |
| Vector stores, embeddings, retrievers, reranker | Partial | `src/workspace_knowledge.rs`, `src/memory_embeddings.rs` | Knowledge base is BM25 text search; one local embedding model serves private profile notes only; Phase 159-R preserves received document content literally unless a content template is explicitly configured (`src/workflow_knowledge.rs`) |
| Agent tool sub-nodes | Partial | `src/agent_tools.rs` | Native allow-listed tools plus MCP; Phase 96 adds bounded arithmetic `calculator` (`src/agent_calculator.rs`), also for linked workflow chat; Phase 97 imports the enabled Calculator attachment as an allow-listed native agent tool (`src/n8n_convert_ai.rs`); Phase 133 adds bounded literal search within one text file; no workflow-as-tool, general web search or automatic sub-agent delegation |
| Tool approval and send-and-wait through chat apps | Partial | `src/approvals_inbox.rs` | In-app Approvals Inbox per node; nothing over Slack, Telegram or e-mail |
| Guardrails node | Partial | `src/workflow_guardrail.rs` | PII, secrets, keywords, custom regex; no jailbreak, NSFW or topical checks |
| MCP client (node, agent tool, registry) | Partial | `src/workflow_mcp_tool.rs`, `src/mcp_connectors.rs` | stdio and streamable HTTP with bearer; no automatic OAuth client registration; presets not verified. The older `mcp_pure` v2 preview is intentionally fixture-only (ADR 0006), not a general connector. Phase 201 persists MCP tool-call receipts for native Agent and MCP Tool nodes. Ambiguous effects stop the workflow, and recovered Agent nodes check the receipt before calling a model |
| MCP server (per workflow, instance, custom bundles) | Partial | `src/mcp_server.rs`, `src/mcp_server_api.rs` | Phase 150: published workflows as tools over Streamable HTTP, one endpoint per workspace (`/mcp`) and one per publication (`/mcp/{slug}`); tools only, plain JSON answers, no stream, no OAuth, no custom bundles of tools |
| Standalone agents with budgets, skills, collections, versions | Partial | `src/agent_profiles.rs`, `src/skill_registry.rs` | Profiles with routines, goals, memory, skills; Phase 99 checks actual profile-default routing configuration in the shared explorer (`src/agent_profiles.rs`, `src/agent_profiles_api.rs`, `web/visual-explorer.js`); no remote verification, no draft/published versions, no sub-agents, no per-agent budget |
| Agent channels | Partial | `src/channel_gateways.rs` | Telegram, Slack, WhatsApp (Evolution), Discord relay; text only; never run against the real services |
| Chat Hub | Has | `src/studio_chat.rs`, `web/cloudroom-chat.js` | Threads, direct-model and workflow modes; Phase 144 requires a workflow link to match the chat workspace at create, update, fork and execution admission; no chat-only role |
| Apps built on workflows | Partial | `src/published_apps.rs` | Chat or form runner page; no dashboards or trackers |
| Evaluations | Partial | `src/eval_suites.rs`, `src/workflow_tests.rs` | Rule assertions; Phase 107 opt-in grouped regex with alternatives, bounded state-set matcher and explicit incomplete result (`src/eval_grouped_regex.rs`); no model-judged metrics, no datasets from tables |
| Gateway credits `[cloud]` | Not planned | — | Paid hosted service |
| LangSmith tracing | Missing | — | Searched `langsmith`, `langfuse` |
| Self-hosted AI starter kit | Has | `docker-compose.yml` | Compose with an optional Ollama profile |

### 5. Credentials and security

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Credential types (324 documented) | Partial | `src/integrations_hub.rs` | 36 header/base-URL templates, none verified against the vendor; configuration check explicitly reports no remote authentication (Phase 91, `src/credential_profiles.rs`) |
| Encrypted credential store, secrets entered in the product | Partial | `src/credential_profiles.rs`, `src/workspace_vars.rs` | Configured credentials store env-var names; Phase 167-R refuses long provider-key-shaped literals on new workflow revisions; no generic detection of all input or historical secrets; no in-product credential entry; encryption at rest is open (`docs/OPERATIONAL_PROTECTION.md` §7) |
| OAuth1 and OAuth2 | Partial | `src/oauth_connections.rs` | OAuth2 code+PKCE, client credentials, refresh; tokens in memory only; no OAuth1 |
| User management (owner setup, e-mail invitations) | Partial | `src/identity.rs` | Members created with a CLI-issued token; no invitations |
| Instance roles | Has | `src/access_roles.rs` | owner, editor, viewer; no custom roles |
| Projects, project roles, sharing `[paid in n8n]` | Partial | `src/studio_workspaces.rs` | Workspaces isolate resources; roles are per instance, not per workspace or workflow |
| 2FA, SSO (SAML, OIDC, LDAP), SCIM, secret vaults, end-user credentials, security and node policies, log streaming (mostly `[paid in n8n]`) | Missing | — | Searched `totp`, `saml`, `oidc`, `scim`, `syslog`; the audit log (`src/studio_audit.rs`) exports CSV/JSON only |
| Security audit reports | Has | `src/studio_security_reports.rs`, `src/studio_system_api.rs`, `web/system-health.js`, `tests/studio_phase255_security_report_smoke.py` | Phase 255 gives Owners persistent, passive workspace reports for ingress, credential references, HTTP actions, native table changes and File Vault ingestion. Findings include remediation and declared coverage. The smoke exercises risk, remediation, exclusions, scope and persistence. |
| SSRF protection and hardening switches | Has | `src/workflow_http.rs`, `src/workflow_web_extract.rs` | Private hosts refused unless allowed |

### 6. Data

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Item model with paired-item lineage | Has | `src/workflow_items.rs`, `src/workflow_join.rs`, `tests/studio_phase206_item_lineage_smoke.py` | Opt-in JSON items have links to prior nodes, ports and item indexes. The item graph supports triggers, Set, conditions, append and positional joins, durable batches, sandboxed Code, local template and Code loops, and replay. Unadapted nodes are refused in item mode. Legacy revisions keep their ordinary payloads. |
| Data tables | Has | `src/workspace_tables.rs`, `src/workflow_data_table.rs` | CSV export; no CSV import found; Phase 157-R scopes runtime record and filter expressions to their executing run |
| Custom variables `[paid in n8n]` | Has | `src/workspace_vars.rs` | |
| Workflow static data | Has | `src/workflow_static_data.rs`, `src/workflow_code.rs`, `tests/studio_phase205_workflow_static_data_smoke.py` | Opt-in workflow and node scopes for small JSON objects in the native Python Code node. Live schedules and webhooks stage updates with the step lease and publish them with a successful run. Concurrent writes detect stale state. Test, manual, workflow Chat and replay executions use scratch state. |

### 7. Integrations

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| App integration nodes (about 430 registered) | Partial | `src/integrations_hub.rs` | No native app nodes. Apps are reached through `http` + credential templates, about 18 MCP presets, OpenAPI/Swagger/Postman import and plugin manifests |
| Database and queue nodes (Postgres, MySQL, MongoDB, Redis, Kafka, MQTT) | Partial | `src/integrations_hub.rs` | Unverified MCP presets for Postgres, MySQL, Supabase; no node, no queues |
| App trigger nodes (105) | Partial | `src/channel_gateways.rs`, `src/studio_triggers.rs` | Generic webhook plus inbound Telegram, Slack, WhatsApp |
| Community nodes, custom node SDK, private nodes | Partial | `src/integrations_hub.rs` | Declarative JSON plugins (HTTP, MCP, script); no registry, no code nodes, WASM refused |
| Workflow SDK (workflows as code) | Missing | — | Workflow JSON only |

### 8. Deployment and operations

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| n8n Cloud hosting and console `[cloud]` | Not planned | — | |
| Self-host install options and cloud guides | Partial | `Dockerfile`, `docker-compose.yml` | cargo, Docker, Compose; no Helm chart, install script, Terraform |
| Databases (SQLite, PostgreSQL); configuration (env vars, config file, `_FILE` secrets) | Partial | `src/sqlite.rs`, `.env.example` | SQLite only on this branch; environment variables only |
| Server CLI | Partial | `src/run_cli.rs`, `src/admin_cli.rs`, `src/main.rs` | `run`, `worker`, `backup`, `auth-entry`, `api-key`; Phase 161: `export` (one workflow or all, to files), `import` (new workflows, or `--replace` as the next revision) and `audit` (the log as JSON or CSV); no credential export/import (there is nothing to export: only variable names are stored), no user reset, no licence or community-package commands, no import of a folder by name |
| Public REST API with scoped keys, idempotency, playground; remote CLI | Partial | `src/main.rs`, `src/identity.rs` | REST API behind optional sessions; Phase 107: API keys with a role (editor or viewer) and an optional end, made on the server's machine; Phase 152: `GET /api/openapi.json`, an OpenAPI 3.1 document of 24 operations (workflows, runs, publications, published endpoints), checked against a running server in CI; Phase 163: `Idempotency-Key` on `POST /api/run/{slug}` (a request sent again is the run of the first) and as a header on `POST /api/runs`; Phase 170: the same on `/v1/chat/completions` and `/v1/responses`; not on the MCP endpoints, chat or Arena; no scope per resource, no playground, the Studio's own routes are not in the document, no remote CLI |
| Backups | Has | `src/backup.rs` | `reddington backup <destination>` |
| Environments and Git source control `[paid in n8n]` | Partial | `src/studio_packages.rs`, `src/workspace_bundle.rs` | File-based packages and bundles; no Git push/pull |
| Embedding (OEM, iframe sign-in) | Missing | — | |
| Monitoring, logging levels, OpenTelemetry | Partial | `src/studio_system.rs` | `/healthz` and `/api/system/health`; Phase 106: `/api/system/metrics` in the Prometheus text format (`src/metrics.rs`), without labels per workflow; Phase 126: independent run-time watchdog checks with incomplete-pass health/counter diagnostics; no log levels or tracing (searched `otlp`) |
| Released versions and update path | Missing | — | `CHANGELOG.md`: 0.1.0, nothing released; needs owner approval |

## Cloudroom

### 1. Core runtime and sessions

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Runs coding harnesses as their own CLIs (Claude Code, Codex, Pi, OpenCode, Cursor, others) | Partial | `src/harness.rs`, `src/harness_api.rs` | Phase 56: any ACP harness the operator defines runs as a chat thread, streaming, with tool pills and permission cards. Only a stand-in was run: no real harness was installed, and none ships in the image. Phase 114: ACP reservation before adding user message (`src/studio_chat_api.rs`, `tests/studio_phase114_harness_admission_smoke.py`); Phase 121: operator-defined turn duration also bounds negotiation, and protocol writes have a bounded deadline (`src/harness.rs`); Phase 125: optional durable cumulative protocol-time reservations by thread (`src/harness_time.rs`), not measured tokens, cost, or total sandbox wall time |
| Isolated sandbox per session (own Linux user, cgroup) | Partial | `src/sandbox.rs`, `src/harness_api.rs` | A sandbox per run for the agent's tools and per chat thread for its harness: own folder, own Linux user and namespaces where the server is root. No cgroup (memory, CPU share) |
| Git branch and worktree per session; setup and teardown scripts | Partial | `src/harness_git.rs`, `src/harness_api.rs`, `tests/studio_phase113_git_threads_smoke.py` | Phase 113: opt-in operator-approved local Git bundle and pinned SHA, independent repository and branch per ACP thread, no shared worktree metadata; real Git with a stand-in peer only; no remote sync, setup/teardown scripts or real harness verification |
| Recording of each harness's native session (journal, snapshots) | Partial | `src/studio_chat.rs`, `src/harness.rs`, `src/harness_turns.rs` | The thread stores the reply and its tool calls, and the harness reopens its own session (`session/load`); Phase 115 adds durable ACP attempt receipts and interrupted-state recovery; Phase 116 keeps opted-in turns running after browser disconnect, with pending permissions and final transcript available on return; Phase 117 provides a bounded active event window; Phase 120 (`src/harness_event_archive.rs`) persists the available terminal event metadata suffix, without event text or native snapshots; still no durable native-history journal, live-crash event recovery or snapshots |
| Teleport of a running session between computer and cloud | Missing | — | Reddington prepares target handoff metadata (`src/session_checkpoints.rs`); Phase 86 (`src/workflow_checkpoint_resume.rs`) continues a deliberately stopped linear workflow locally on its pinned revision, not a running harness or provider transfer |
| Live event stream that resumes by sequence | Partial | `src/studio_live_api.rs`, `src/studio_chat_api.rs` | Live API SSE supports `Last-Event-ID`; Phase 116: opted-in ACP turns can outlive a browser connection; Phase 117: `src/harness_api.rs` exposes a bounded in-memory sequence window and gap for the matching active turn, with live text preview in `web/cloudroom-chat.js`; no live text replay after settlement or restart; Phase 120 stores bounded, read-only terminal event metadata only Phase 260 permits certified local workflow Chat turns to continue when a browser disconnects and links the persisted user turn to its run. Scoped observation restores retained run events by sequence and signals an unavailable cursor. This covers run events, with direct-model and ACP text outside the durable event stream. |
| Prompt queue while busy (edit, reorder, cancel) and steering a running turn | Partial | `src/harness_queue.rs`, `src/harness_queue_drafts.rs`, `src/studio_chat_api.rs`, `web/cloudroom-chat.js` | Phase 118: bounded process-local FIFO for opted-in background ACP turns; actual admission, pending cancellation and origin revocation, no overtaking; Phase 119: original actor can edit waiting text, owners reorder waiting items and editors reorder adjacent own items; Phase 123 fences the exact queued provider snapshot and refuses configuration changes before admission; Phase 124 persists waiting prompt drafts and allows the original actor to reauthorize after restart, with atomic admission/consumption; never restores login authority or steers a running turn |
| Interrupt a turn | Has | `src/token_streams.rs` | Stream cancel and run cancel stop the model call |
| Idle sleep, wake and crash recovery of agent processes | Partial | `src/queue_workers.rs` | Steps of dead workers are reclaimed; no long-lived agent process to resume |
| Compact, rewind, fork | Partial | `src/studio_chat.rs`, `src/harness_compaction.rs`, `src/harness_api.rs` | Fork from a message; Phase 122: reviewed thread summary, optionally drafted by an explicitly selected local model, anchors earlier messages and starts a fresh ACP session while keeping full transcript and sandbox; no native in-place compaction, automatic compaction or rewind |
| Child threads started by an agent, parent notified | Partial | `src/studio_chat.rs`, `src/harness_api.rs`, `web/cloudroom-chat.js`, `src/workflow_crew.rs` | People can create bounded independent ACP children, inspect their status on demand, and explicitly send one prompt to 1–8 selected children with independent admission receipts (Phase 137); no agent spawn or parent notification |
| Side chat on a copy of the conversation | Has | `src/side_chat.rs` | |
| Attachments (files to 100 MiB, chunked) | Partial | `src/workspace_files.rs` | 10 MB per file, single upload |
| Model, reasoning effort and speed tier per session | Partial | `src/studio_chat.rs` | Provider and model per thread; no effort or tier (searched `reasoning`) |
| Harness sign-in on the server; several subscription accounts | Missing | — | Providers use API-key env names; no subscription logins |
| Continue on another signed-in account at a plan limit | Not planned | — | Excluded by the owner |
| Command Guard and disk safety | Partial | `src/command_guard.rs`, `src/studio_system.rs`, `tests/studio_phase194_database_capacity_smoke.py` | Phase 190: a fixed list of destructive commands refused to agents in every permission mode. Phase 194: doctor and Studio report SQLite filesystem capacity on Unix and warn below 64 MiB. No write admission check or harness command inspection |
| Localhost previews through a tunnel | Missing | — | |
| Dashboard and diagnostics | Has | `src/studio_system.rs`, `src/process_usage.rs`, `web/system-health.js`, `tests/studio_phase257_process_diagnostics_smoke.py` | Queue, workers and guard counters. Phase 257 shows Linux server CPU and resident memory and lets Owners download a versioned diagnostic allowlist. API and browser tests cover authorized download and CPU/RAM reporting. |
| HTTP API for every feature, bearer token, request-ID idempotency | Partial | `src/main.rs`, `src/identity.rs` | REST with optional sign-in; idempotency keys on `POST /api/runs` (body field, and since Phase 163 the `Idempotency-Key` header), on published `POST /api/run/{slug}` (Phase 163), on `/v1/chat/completions` and `/v1/responses` (Phase 170) and on signed webhook deliveries; not on chat, Arena, the MCP endpoints or any other write |
| Self-host installer, service unit, upgrade with rollback | Partial | `Dockerfile`, `docker-compose.yml` | Docker only |
| Skills, settings and login sync between computer and cloud | Missing | — | |
| Hosted cloud and Cloud Credits | Not planned | — | A hosted service for other people (accounts, credits, billing) is deferred by the owner until they decide to sell one. Per-session sandboxes on the owner's own server are the row "Isolated sandbox per session" above |

### 2. Desktop app and devices

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Desktop app (macOS, Linux, Windows, self-updating) | Missing | — | Browser Studio only (searched `electron`, `tauri`) |
| Phone access (PWA through the Connect relay) | Missing | — | No relay, no PWA manifest |
| Execution machines (enroll hosts, SSH machines, other Macs) | Partial | `src/compute.rs`, `src/compute_api.rs` | Phase 54: a machine is registered with a pinned host key and agents run commands, jobs and file transfers on it inside a session a person opens. Phase 140 bounds local transfer reads/writes and refuses multiply linked/special-mode local files (`src/agent_runtime.rs`). It is not a worker: whole sessions or harnesses do not move there, and extra workers must still share one SQLite file |
| Thread splits (up to 8 panes) | Partial | `web/studio-views.js` | Canvas, Split and Chat views |
| Message editing (replace a message and later turns) | Partial | `src/studio_chat.rs`, `web/cloudroom-chat.js`, `tests/studio_phase189_edit_message_smoke.py` | Phase 189: an earlier message goes back to the box, and it and all after it out of the thread. Not on harness threads: fork is the nearest there |
| Automatic thread naming and purpose line | Has | `src/studio_chat.rs`, `src/studio_chat_api.rs`, `web/cloudroom-chat.js`, `tests/studio_phase183_thread_title_smoke.py` | Phase 252 stores a first-message title and editable purpose, with a deterministic fallback and explicit clearing. Phase 183 provides an optional refinement from an authorized local model. The title revision prevents a delayed suggestion from overriding a manual rename. |
| Custom keyboard shortcuts; themes and theme preview | Missing | — | Fixed shortcuts, one dark theme. Themes are cosmetic: the owner may reclassify |
| Custom ACP agents and custom models | Partial | `src/model_providers.rs` | Any OpenAI-compatible model can be registered; ACP as above |
| Agent instruction files (AGENTS.md); custom-instructions | Partial | `src/studio_chat.rs`, `src/agent_profiles.rs` | Persona per thread, prompt per agent profile; no instruction files |
| Skills as SKILL.md folders (user, project, plugin tiers) | Partial | `src/skill_registry.rs` | Own skill records with versions; Phase 106 records explicit enable/disable atomically (`src/agent_memory.rs`, `src/skill_registry.rs`); Phase 110: portable text-only SKILL.md import/export in `src/skill_markdown.rs`; Phase 170-R records restored content and its history atomically, preserving activation in the write transaction; Phase 171-R commits recorded Studio and agent creates/edits with their history transaction; agent edits preserve activation; no folder, project or plugin tiers |
| Plugin system (about 50 plugins with app and server code) | Partial | `src/integrations_hub.rs` | Declarative JSON manifests only |
| CLI (`room-cli`: threads, machines, previews, storage) | Partial | `src/run_cli.rs` | `reddington run`, `worker`, `backup`, `auth-entry` |

### 3. Plugins

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| ask-user-question | Partial | `src/workflow_human_input.rs` | Form node on the canvas; an agent cannot ask mid-turn |
| automations (Loops on a schedule or webhook, with review) and create-loop | Has | `src/workspace_routines.rs`, `src/studio_triggers.rs` | Runs workflows, not harness threads; the generator can set a schedule trigger from a prompt. Phase 87 routine history distinguishes actual memory reads from confirmed mutations; Phase 98 rejects mismatched workflow-level modes for pinned revisions before admission; Phase 145 matches routine and workflow workspaces before create, update, plan and dispatch |
| auto-compact, director, drafts, scheduled-send | Missing | — | |
| computer-use | Missing | — | |
| File panes: monaco-editor, pdf-preview, editor-3d, video-review, inline-vis | Missing | — | Code node has a plain text editor |
| github and repo-sync | Missing | — | Only an unverified GitHub MCP preset |
| gpu | Partial | `src/compute.rs`, `src/compute_rental.rs`, `tests/studio_phase54_ssh_compute_smoke.py`, `tests/studio_phase55_gpu_rental_smoke.py` | Phase 54: a machine the owner already has, over SSH (time-boxed sessions a person opens, jobs stopped at the end). Phase 55: an instance rented on the owner's own provider account, described as three HTTP calls (key by env name, price card a person approves, per-session and monthly ceilings, destroyed when the session ends and retried until confirmed). Phase 95: uncertain create without id fences the provider until owner console attestation, with an estimate reserved (not a provider-confirmed destroy). Phase 166-R gate repair serializes approval/driver registration and rechecks current creation state before recovery (`src/compute_rental_api.rs`). Tested against a stand-in provider only: no real provider and no real GPU were used. No provider catalogue; billing in credits is not planned |
| internet-watch, keep-awake, skill-cleanup | Missing | — | |
| organization and shared-projects | Partial | `src/access_roles.rs`, `src/studio_workspaces.rs` | Shared instance with three roles; no per-project sharing or take-over |
| provider-retry | Partial | `src/workflow_resilience.rs`, `src/workflow_model.rs`, `integrations/openai_chat.py`, `tests/studio_phase172_provider_wait_smoke.py` | Up to 3 retries per node, short backoff; Phase 172: a retry waits what the provider asked for with `Retry-After` or `retry-after-ms` on a 429 or 503, shown as **Next try** in the run's events; a wait of more than five minutes, or than the run's time leaves, is not cut short: the step fails at once and is not started again by itself; only for the step that made the call (`llm`, first call of `agent`): no wait inside a harness or chat turn, none shared by the other calls to that provider, no reading of `x-ratelimit-reset-*`, no wait until a subscription's limit resets |
| provider-usage | Partial | `src/studio_analytics.rs` | Token and cost analytics; no subscription plan usage |
| provider-cloudroom-agent and provider-uncensored (paid with Cloud Credits) | Not planned | — | Reddington registers local or own-key models, including abliterated ones |
| push-notifications | Partial | `src/workflow_notify.rs`, `web/notifications-feed.js` | In-app feed and Slack/Discord/Telegram/webhook alerts; no browser or OS notifications |
| secrets (masked form, values written to a dotenv file) | Missing | — | By design no secret value is entered in the Studio |
| sites and the hosting skill (published static sites) | Missing | — | |
| storage skill (private files to 5 GB) | Partial | `src/workspace_files.rs` | Local File Vault, 10 MB per file |
| snippets | Has | `src/prompt_library.rs`, `web/chat-snippets.js`, `tests/studio_phase187_chat_snippets_smoke.py` | Prompt templates with variables; Phase 187: put into a chat thread's message by a slash and letters of the name. Only in that box |
| swarm | Partial | `src/workflow_crew.rs`, `src/harness_api.rs`, `web/cloudroom-chat.js` | Fixed crew members; explicit operator dispatch to existing independent ACP children (Phase 137); no automatic task split or coordination |
| tasks | Partial | `src/profile_kanban.rs` | Per-profile board with cards and dependencies, moved by hand; no delegation |
| workflows (durable multi-agent workflows) | Has | `src/workflow_nodes.rs`, `src/sqlite.rs` | As a visual graph, not JavaScript |
| streamer-mode, time-in-cloudroom, wallpaper | Not planned | — | Cosmetic |

### 4. Bundled skills

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| browser-harness (drive a real browser) | Missing | — | Searched `browser`, `screenshot` |
| deepapi (web search, research, scraping) | Partial | `src/workflow_web_extract.rs` | Page reader only; no search |
| Prompt skills: adr-verbatim, decisions, file-tree, malware-scan, risky-changes, self-archive, setup-help | Missing | — | No bundled skill content |

## Hermes Agent

### 1. What it is and how it runs

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Interactive CLI and TUI | Missing | — | `reddington run` executes one workflow; there is no chat CLI |
| Desktop app and mobile apps | Missing | — | |
| Webapp with a sign-in gate | Has | `web/index.html`, `src/identity.rs` | |
| Gateway: one process for channels, schedules and API | Has | `src/main.rs`, `src/channel_gateways.rs` | No service installer |
| Install methods and platforms | Partial | `Dockerfile` | cargo and Docker; no install script, Nix, Windows or Termux packages |
| Hermes Cloud | Not planned | — | |
| Import from other agents; 17 UI languages | Missing | — | The n8n converter is the only importer (Phase 61: triggers, conditions, expressions that read one field, list, date, hash, stop and respond nodes; Phase 80: If nodes with several tests; Phase 81: Merge as a join; Phase 84: AI Agent, Basic LLM Chain and OpenAI message nodes become `llm` nodes; Phase 97: AI Agent with enabled Calculator becomes `agent` with the native calculator only, `src/n8n_convert_ai.rs`; other integrations remain partial); UI is English |

### 2. Agent loop

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Tool-calling loop | Has | `src/agent_runtime.rs`, `src/main.rs` | Plain-JSON tool protocol; Phase 111 records incomplete loops as failures, with bounded follow-up calls and no automatic repeat of side effects |
| API modes (chat completions, Responses, Anthropic, Bedrock, Codex app server) | Partial | `src/model_providers.rs` | OpenAI-compatible chat completions only |
| Iteration limit and wall-clock budget | Has | `src/agent_tools.rs`, `src/agent_runtime.rs` | 1–16 tool calls, step time budget, run ceilings |
| Parallel tool calls, `execute_code`, subagent options and receipts | Missing | — | One tool call per model reply |
| Planning (`todo_list`, `/plan`) | Partial | `src/permission.rs`, `src/agent_todo.rs`, `src/agent_runtime.rs` | `plan` mode is a dry run; Phase 112 adds native attempt-local todo list/write, not cross-session persistence or slash commands |
| Subagents (`delegate_task`) | Partial | `src/workflow_crew.rs`, `src/delegation.rs` | Crew and sub-workflow on the canvas; agent delegation covers two pure tools only |
| Standing goals and `/loop` | Partial | `src/profile_goals.rs`, `src/workspace_routines.rs` | Goal records moved by hand, scheduled routines; no judge loop |
| Kanban with a dispatcher that starts agents | Partial | `src/profile_kanban.rs` | Manual board; no dispatcher |
| Mixture of Agents | Partial | `src/workflow_crew.rs` | `parallel_merge` and `debate` crews; Phase 149 scopes the crew task prompt to its executing run and records the actual task; not a provider |
| Context compression, context engines, prompt caching | Partial | `src/context_window.rs`, `src/studio_chat.rs`, `src/agent_tools.rs`, `tests/studio_phase200_native_context_smoke.py` | Byte-bounded recent history in native Chat and Agent follow-ups. No automatic summarizer, configurable context engine or provider prompt caching |
| Interruption and turn controls (steer, queue, `/stop`, `/btw`, `/retry`, `/undo`) | Partial | `src/token_streams.rs`, `src/side_chat.rs`, `src/studio_chat.rs`, `tests/studio_phase186_undo_last_smoke.py` | Stop, Side Chat, fork; prompts queued on harness threads only; Phase 186: the last message taken back or asked again, not on harness threads. No steer, no queue for a model thread, and buttons, not commands |
| Retries, fallback chain, outage recovery | Partial | `src/workflow_resilience.rs`, `src/workflow_router.rs` | Node retry up to 3 (up to 5 attempts with `retry`); Phase 172: a retry waits what a provider asked for on a 429 or 503 (`Retry-After`, `retry-after-ms`), and a step asked to wait more than five minutes fails at once instead of calling early; fallback only inside a `router` node and an agent's fallback provider; no retry inside an agent's tool loop, no jittered backoff, no credential rotation, no recovery of a chat turn after an outage |
| Tool-loop guardrails and verify-on-stop | Partial | `src/agent_loop_guard.rs`, `tests/studio_phase191_tool_loop_guard_smoke.py` | Phase 191: an agent that repeats calls and gets nothing new is told, then stopped, besides the iteration cap. No verify-on-stop |
| Checkpoints and rollback of files | Partial | `src/session_checkpoints.rs`, `src/workflow_checkpoint_resume.rs` | Session snapshots; Phase 86 local, revision-pinned continuation after an engine-created checkpoint in a stopped linear workflow; skill and workflow versions; no file snapshots |

### 3. Tools and toolsets

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Toolsets and presets | Has | `web/agent-profiles.js`, `src/agent_toolsets.rs`, `src/agent_runtime.rs`, `tests/studio_phase204_named_agent_toolsets_smoke.py` | Built-in presets and workspace-scoped named lists with create, update and delete. Agent nodes and profiles copy catalog tool IDs. Saved workflow revisions and linked Chat keep using their saved allow-lists and runtime permissions. |
| Terminal, background processes, remote backends | Partial | `src/agent_tools.rs` | `shell_run`: foreground, local, 1–60 s, off by default |
| File tools and LSP diagnostics | Partial | `src/agent_tools.rs` | list, read, write; Phase 131 rejects resolved symbolic aliases into the private session directory; Phase 132 checks ownership and multiply linked files along lexical and resolved sandbox paths (`src/sandbox.rs`); Phase 133 adds `fs_search` for one bounded text file (line numbers only); Phase 134 adds `fs_patch` for one exact literal replacement with a unique occurrence; Phase 138 bounds and scopes listing and reading; Phase 139 bounds final append size, checks credential-shaped append boundaries and refuses hard-linked/special-mode writes; no unified diff, recursive search or diagnostics |
| Web extract | Has | `src/workflow_web_extract.rs` | Also the agent tool `web_fetch`; Phase 90 removes hidden inline HTML and pinned model replies from both research templates; Phase 148 uses run-local templates and retains the exact prepared request for extraction settlement |
| Web search and its backends, `x_search`, browser tools, credential vault, computer use | Missing | — | Searched `web_search`, `browser`, `computer_use` |
| Vision and video analysis | Partial | `src/workflow_media.rs` | Images with recognized MIME-matching raster headers reach multimodal model paths; no full decoder, no real provider capability check, no agent tool, no video |
| Image and video generation, TTS, speech-to-text, voice mode | Missing | — | Searched `tts`, `image_gen`, `whisper` |
| `clarify` | Partial | `src/workflow_human_input.rs` | Form node; not callable by an agent |
| Memory and skills tools | Has | `src/agent_tools.rs`, `src/agent_memory.rs` | |
| Other tools: cron, kanban, connections, catalog, desktop, phone, Discord admin, Home Assistant, A2A, tool search | Missing | — | |
| MCP client | Partial | `src/mcp_connectors.rs`, `src/workflow_mcp_tool.rs` | stdio and HTTP; no sampling, elicitation, resources, mTLS or spend limits |
| MCP server | Partial | `src/mcp_server.rs` | Phase 150: published workflows as tools; the agent itself, its sessions and its skills are not exposed |
| Nous Tool Gateway | Not planned | — | Paid subscription service |
| Outbound messaging | Has | `src/workflow_notify.rs`, `src/channel_gateways.rs` | |

### 4. Memory

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Built-in memory with tool and prompt injection | Has | `src/agent_memory.rs` | 256 entries per agent; no separate user profile file |
| Write approval and scanning of entries | Partial | `src/agent_tools.rs`, `src/agent_memory.rs` | Tools follow the node's permission mode, no staged review; secret material is refused, no injection or Unicode scan |
| Background review; user modelling; external providers | Missing | — | |
| Session search | Partial | `src/studio_chat.rs`, `src/agent_runtime.rs`, `src/chat_run_origin.rs`, `tests/studio_phase247_session_search_smoke.py` | Thread titles and earlier messages in the workflow conversation that originated the run remain searchable within their existing scope. Phase 254 adds bounded search of explicitly shared workflow threads by an authorized reader revision using a loopback model. Broader discovery, navigation and historical reading modes still need qualification. |
| Learning journey | Partial | `src/agent_memory.rs` | List and delete memories, skill version list including explicit activation changes (Phase 106); no broader timeline |
| Isolation per agent | Has | `src/profile_scope.rs`, `src/agent_memory.rs` | |

### 5. Skills

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| SKILL.md format | Partial | `src/skill_markdown.rs`, `src/skill_registry_api.rs`, `web/visual-explorer.js` | Phase 110: name/description scalar front matter and Markdown instructions, imported disabled; Phase 146 accepts single quotes and restricted two-space-indented folded/literal description blocks; no other metadata, general YAML, resources or tool grants |
| Progressive disclosure and self-authoring | Has | `src/agent_tools.rs`, `src/agent_memory.rs` | `skill_list`, `skill_read`, create, update, rollback |
| `/learn`, curator, project-local and per-channel skills | Missing | — | |
| Bundled (43) and optional (142) skills | Missing | — | |
| Skills Hub and trust levels | Partial | `src/studio_packages.rs` | Skills travel in hash-checked packages; no hub, no trust tiers |

### 6. Messaging gateways

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Platforms (21 bundled, 8 catalog) | Partial | `src/channel_gateways.rs` | Telegram, Slack, WhatsApp (Evolution), Discord via relay; none run against the real service |
| Media, voice, files, reactions, typing, streaming | Missing | — | Text only |
| Allow-lists, DM pairing, admin tiers, group rules | Missing | — | Searched `pairing`, `allowed_users`; requests are verified per channel secret only |
| Reliability (ledger, resume, circuit breaker) | Partial | `src/channel_gateways.rs` | Message log, duplicate-webhook guard, retried routine delivery |
| In-chat commands and cross-surface handoff | Missing | — | |
| Inbound webhooks (HMAC, templates, recipes) | Partial | `src/studio_triggers_api.rs` | Shared secret or bearer, Basic or JWT (HS256) since Phase 76; a signed body (HMAC-SHA256) since Phase 164. No templates or recipes |
| Several agents with separate bots | Has | `src/channel_gateways.rs` | One gateway per workflow or agent profile |

### 7. Scheduling and automation

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Cron scheduler | Has | `src/workflow_schedule.rs`, `src/workflow_schedule_supervisor.rs` | |
| Schedule formats and job features | Has | `src/schedule_phrases.rs`, `src/studio_triggers.rs`, `tests/studio_phase230_schedule_formats_smoke.py` | `@every`, `interval:N`, 5-field cron with lists, ranges and names, or 6 fields with the seconds first (Phase 181, `next_cron_ms` in `src/workflow_nodes.rs`), `@daily`-style shortcuts, time zone (Phase 78), one time and no other with `at:` (Phase 157) or a length of time after the line is set with `in:30m` (Phase 177, `one_shot_due` in `src/workflow_nodes.rs`), a schedule that repeats spread with `jitter:5m` at its end (Phase 179, `next_due_ms` in `src/workflow_nodes.rs`: up to 1 hour later, worked out from the trigger's place and the time and so not unpredictable); Phase 230 adds calendar phrases with weekday lists, named intervals, ISO instants and compound durations, with the existing cron zone rules and preserved one-shot state when resaving equivalent aliases |
| Scheduling by the agent in natural language | Partial | `src/workflow_generate.rs` | Generator sets a schedule trigger from a prompt; no agent tool |
| Script-only jobs and event-triggered jobs | Has | `src/studio_triggers.rs` | A workflow without model nodes; webhook triggers |
| Delivery targets | Partial | `src/profile_routine_delivery.rs`, `src/channel_gateways.rs` | Local inbox and one chat per rule |
| Failure handling | Partial | `src/studio_dlq.rs`, `src/studio_doctor.rs` | Dead-letter queue with manual replay, paused triggers; Phase 178: `reddington doctor` and the Studio's self-check say how many failed runs wait in the queue, among the checks of the installation; no automatic re-run and no reminders |

### 8. Models and providers

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| OAuth and subscription providers; subscription proxy | Missing | — | |
| API-key providers and cloud platforms | Partial | `src/model_providers.rs` | Any OpenAI-compatible base URL; no native Anthropic, Gemini, Bedrock, Vertex, Azure |
| Local models, custom endpoints, model switching | Has | `src/model_discovery.rs`, `src/studio_chat.rs` | Ollama, llama.cpp, LM Studio, vLLM discovery |
| Fallbacks | Partial | `src/workflow_router.rs` | Only inside a `router` node |
| Credential pools, provider routing, auxiliary models | Missing | — | |
| Credential storage | Has | `src/model_providers.rs` | `api_key_env` names |
| External secret sources | Missing | — | |

### 9. Safety and isolation

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Isolation postures | Partial | `Dockerfile` | Whole process in Docker; no per-tool sandbox backend |
| Command approval and per-tool rules | Partial | `src/permission.rs`, `src/approvals_inbox.rs` | Approval per node; tools inside an agent loop are not approved one by one |
| Approval scope and hardline blocklist | Partial | `src/command_guard.rs`, `tests/studio_phase190_command_guard_smoke.py` | Phase 190: a hardline blocklist for `shell_run` and `compute_run`, with no switch. An approval has no scope: none for a session or for a pattern (searched `allowlist`) |
| YOLO mode | Has | `src/permission.rs` | `full_access` |
| File-write safety, secrets kept from child processes, redaction, SSRF guard | Has | `src/agent_tools.rs`, `src/workflow_mcp_tool.rs`, `src/workflow_http.rs`, `integrations/net_guard.py` | The SSRF guard covers the `http` and `web_extract` tools. An MCP server over HTTP is reached at the address its owner configured, private or not. Phase 138 bounds directory inspection and hides inaccessible entries; file reads enforce their actual byte bound. Phase 139 checks final append size and credential shape, and rejects hard-linked/special-mode writes. Phase 141 removes credential-shaped object keys from shared redaction paths and redacts agent tool results before clipping (`src/workflow_nodes.rs`, `src/workflow_resilience.rs`). No website blocklist |
| Docker hardening and egress proxy | Missing | — | `Dockerfile` sets no user, capability or resource limits |
| Content and supply-chain scanning | Missing | — | |
| Managed scope | Partial | `src/ops_guard.rs` | Instance ceilings a workflow cannot raise; nothing else is pinned |

### 10. Configuration, profiles, sessions, research

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Configuration, setup wizard, doctor | Partial | `src/studio_system.rs`, `src/studio_doctor.rs`, `src/doctor_cli.rs` | Env vars and a self-check; Phase 178: `reddington doctor [--json]` checks, without a server, the settings a start refuses, the database file and its layout, and the self-check on it, each with a level and a fix (the self-check in System Health shows the same levels and fixes); it mends nothing itself, covers six of the start-up settings, and makes no call to a provider; no setup wizard |
| Profiles | Has | `src/agent_profiles.rs` | |
| Agent distributions and backup | Partial | `src/workspace_bundle.rs` | Bundles carry workflows, prompts, skills; not agent profiles |
| Personality | Has | `src/studio_chat.rs`, `web/chat-persona.js`, `tests/studio_phase188_default_persona_smoke.py` | Persona per thread; Phase 185: begun from a prompt of the workspace's library, or kept there as a preset; Phase 188: one that new threads of the workspace begin with. Chat threads only |
| Context files and `@` references; skins, themes, pets | Missing | — | Appearance items are cosmetic: the owner may reclassify |
| Session storage, resume, pinning; usage analytics | Has | `src/studio_chat.rs`, `src/studio_analytics.rs` | |
| Session export | Partial | `src/studio_chat_api.rs`, `src/studio_chat.rs`, `tests/studio_phase226_chat_export_privacy_smoke.py` | Markdown, JSON and single-session JSONL. Phase 253 reconciles the 226-R workspace export boundary and checks each selected representation for credential-shaped content and known sensitive workspace values. Bulk archives, import, HTML, QMD and trace formats remain open. |
| Trajectory export and compression | Missing | — | |
| Batch runs over a dataset | Partial | `src/eval_suites.rs` | Eval suites across providers; no resumable batch runner |

### 11. Extensibility

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Plugin system | Partial | `src/integrations_hub.rs` | Declarative HTTP, MCP and script operations; no code plugins |
| Plugin SDK, catalog, desktop plugin SDK | Missing | — | |
| Hooks (lifecycle, shell, signed webhooks) | Missing | — | Searched `hook`: only webhooks |
| API server | Partial | `src/published_apps_api.rs` | `/v1/chat/completions` and `/v1/models` for published workflows; Phase 102: `stream: true` sends the answer as the model writes it when the workflow ends in one model node; Phase 151: `/v1/responses` for text in and one text message out, plain or as typed events (`src/openai_responses.rs`); responses are not stored, no tools of the caller's own |
| ACP server, TUI protocol, Python library, A2A | Missing | — | Searched `a2a` |
| Observability (OpenTelemetry, Langfuse) | Missing | — | |
| Open WebUI as a front end; Buzz; Teams pipeline | Unverified | `src/published_apps_api.rs` | An OpenAI-compatible endpoint exists; not tried with Open WebUI; no Buzz or Teams code |

## Largest gaps, in suggested order

Licences come first. n8n's source and assets must not be copied: its licence does not allow it and `AGENTS.md` forbids it, so every n8n item below is an independent implementation from behaviour. Cloudroom is Apache-2.0 and Hermes Agent is MIT; reusing code from either needs attribution and a per-file licence and dependency review first.

Sizes: S = days, M = one phase, L = several phases.

**Asked for by the owner on 2026-12-26, ahead of this order:** an isolated sandbox per agent session on the owner's own server (started in Phase 53 for workflow runs: `src/sandbox.rs`; the Hermes isolation gate stays pending), GPU work on a machine the owner already has, over SSH (done in Phase 54: `src/compute.rs`; not checked against a real GPU) and GPU sessions on the owner's own provider account (done in Phase 55: `src/compute_rental.rs`; tested against a stand-in provider only, so the first use with a real account needs the owner watching the provider's console). A hosted service for other people stays out, by the owner's decision, until the service is sold.

1. Data and flow nodes (n8n) — done as `transform` operations: sort, limit, dedupe, summarize/aggregate, split out (Phase 57); date and time, hash/HMAC, encodings, merge and compare of two lists (Phase 59); stop-and-error and respond-to-webhook with webhook answer modes (Phase 60). Named time zones in date operations since Phase 79, including calendar month/year differences since Phase 108 (the system's zone database, no dependency). Left: MD5/SHA-1 and JWT (each needs a dependency), binary responses. Phase 233 adds bounded read-only SQL over two item-local JSON lists.
2. Expression functions and drag-to-map (n8n) — M. Done: 33 functions on template tokens, list positions and `$now` (Phase 62). Phase 105: binary arithmetic between numeric input fields. Phase 109: drag tokens from the Map Data picker onto supported fields. Phase 128: literal conditional `if_equal`; Phase 163-R: scalar field operands for equality and its two results. Phase 232 adds drag from the separate input pane. Arbitrary expressions and external expression libraries remain open
3. Webhook and schedule options (n8n, Hermes) — done. One-shot times `at:` on triggers and routines (Phase 157), files on a webhook, as a form or as the body, into the File Vault (Phase 156), a test URL that listens for one call (Phase 153), response modes (Phase 60), cron lists and ranges (Phase 61), Basic/JWT, CORS preflight, IP list and raw body (Phase 76), schedule time zone, names and shortcuts (Phase 78)
4. Editor ergonomics: selection of several nodes, run up to a node, tags and folders, convert to sub-workflow (n8n) — M. Done: deactivate, duplicate, copy/paste of one node (Phase 77), run up to node (Phase 82), multi-select and group movement (Phase 94), confirmed and undoable deletion of selected ordinary linear chains (Phase 142), bounded static chain copy/paste (Phase 164-R) direct duplication (Phase 165-R), and mouse rectangle selection (Phase 166-R)
5. Agent loop depth: context compression, loop guardrails, queued and steered messages, todo tool (Hermes, Cloudroom) — M. Phase 111: incomplete tool loops fail honestly, bounded follow-up and no automatic re-execution after a loop stop. Phase 112: bounded attempt-local todo list/write. ACP threads: reviewed context compaction (Phase 122), queued prompt configuration fencing (Phase 123), inert crash recovery drafts (Phase 124), cumulative protocol time reservations (Phase 125). Remaining: native context steering, token/cost limits, real harness qualification.
6. Delegation an agent can call: child agents with their own context, swarm, dispatcher for the kanban (Hermes, Cloudroom) — M. Phases 127 and 137: people can create independent ACP children, read status and explicitly dispatch one prompt to selected children; agent-driven creation, automatic parent notification and dynamic task decomposition are not implemented.
7. Agent tools: file search and exact literal patch (Phases 133–134), bounded and scoped listing/read (Phase 138); Phase 143 adds bounded linked session title search; remaining background processes, clarify, cron, message-content search, command blocklist (Hermes, Cloudroom) — M
8. SKILL.md import/export, a bundled skill set, skill curator (Hermes, Cloudroom, n8n) — M. Phases 110 and 146: portable two-field SKILL.md import/export and restricted description scalars; left: richer metadata, resource files, bundled skills and curator
9. MCP server: expose workflows and agents as MCP tools (n8n, Hermes) — M. Done: published workflows as tools at `/mcp` and `/mcp/{slug}` (Phase 150). Left: agents as tools, a stream with progress, OAuth for clients
10. Gateway controls: allow-lists, pairing, mention rules, in-chat commands (Hermes) — M
11. API surface: scoped keys with expiry, OpenAPI file, `/v1/responses` (n8n, Hermes) — M. Done: streaming on `/v1/chat/completions` while the model writes (Phase 102), API keys with a role and an end (Phase 107), `/v1/responses` for published workflows (Phase 151), an OpenAPI document of the routes a program uses (Phase 152). Left: stored responses
12. Housekeeping: save options, custom execution data, log levels (n8n) — M. Done: run keep time (Phase 100), workflow timeout (Phase 103), run keep count (Phase 105), Prometheus metrics at `/api/system/metrics` (Phase 106; a read-only API key for a scraper since Phase 107), a keep time for run data per workflow, apart for success and failure (Phase 108; the run stays listed, unlike n8n's "do not save"). Phase 234 adds execution metadata and time saved against the pinned manual baseline.
13. Git work: branch or worktree per agent session, repo sync (Cloudroom) — L. Phase 113: independent local seeded repositories in isolated ACP threads; repository sync and setup/teardown scripts remain missing
14. Session teleport and enrolment of other machines (Cloudroom) — L
15. Localhost previews and published static sites (Cloudroom) — L

Items 16–25 each need a new dependency, a paid service, real third-party accounts or an owner decision; the flag says which.

16. External coding harnesses as CLIs with recorded sessions, queue, sleep and wake (Cloudroom) — L — needs real Claude Code, Codex and Pi accounts to verify
17. Native app nodes and triggers, GitHub issues and pull requests, and the four existing channel gateways checked against real services (n8n, Hermes, Cloudroom) — L — needs real third-party accounts
18. Native provider APIs (Anthropic, Gemini, Bedrock, Vertex), subscription logins, credential pools (n8n, Hermes) — M — needs accounts; subscription logins need an owner decision
19. Desktop app, phone access, browser notifications (Cloudroom, Hermes) — L — new dependency (app shell); phone access needs a relay service or the owner's own tunnel
20. Web search, browser automation, computer use, image/video/voice (Hermes, Cloudroom) — L — new dependencies and paid APIs
21. JavaScript code node and expressions; OS-level sandbox for code and shell (n8n, Hermes, Cloudroom) — L — new dependency
22. Vector store and embeddings for the knowledge base, reranking (n8n) — M — new dependency or model
23. Encrypted credential store, secret vaults, encryption at rest, 2FA, SSO, SCIM (n8n) — L — owner decision on keys; new dependencies
24. PostgreSQL, multi-host queue, high availability (n8n) — L — separate line of pull requests; new dependency
25. Any reuse of Hermes or Cloudroom code; a first tagged release (all) — owner decision: per-file licence review, release approval

## Where Reddington already goes further

Only items shown in Reddington's code and not shown in the three inventories.

| Item | Evidence | What the inventories show instead |
| --- | --- | --- |
| Configured credentials store environment-variable names, not their resolved values | `src/credential_profiles.rs`, `src/model_providers.rs`, `src/workspace_vars.rs` | n8n keeps encrypted values; Hermes keeps keys in `.env` and `auth.json`. No in-product credential entry. Phase 167-R adds a narrow new-revision provider-key fence; arbitrary user-supplied data and historical documents may still contain secret material, so this is not a global no-secret-storage claim |
| Ceilings per run on model tokens, estimated cost and steps, for any workflow and its sub-workflows, checked before a call is sent | `src/run_limits.rs` | Nearest: n8n agent cost caps (Preview) and periodic execution caps `[paid]`; Hermes turn and time budgets; Cloudroom per-workflow call caps |
| Published endpoints serve only a revision whose whole test suite passed | `src/release_gate.rs` | n8n has human reviews `[paid]` and evaluations, not a test-gated endpoint |
| Streamed text from worker processes is fenced by attempt, so a worker that lost its lease cannot write into the retry | `src/run_token_relay.rs` | Not described in any inventory |
| Worker pool and separate worker processes on SQLite alone | `src/queue_workers.rs`, `Cargo.toml` | n8n's queue mode needs Redis and PostgreSQL. Not claimed against Cloudroom, whose core is also one Rust service. Reddington still needs `python3` for its helper scripts |
| Providers classed `standard`/`abliterated` and `local`/`cloud`, with a router that falls back on refusal | `src/model_providers.rs`, `src/workflow_router.rs` | No refusal-based fallback in the inventories |
| Model arena with pick-a-winner, run-to-run diff, execution profiler, preflight checker | `src/studio_arena.rs`, `src/run_compare.rs`, `src/run_profile.rs`, `src/workflow_preflight.rs` | Not listed for the other products |
