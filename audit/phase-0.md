# Phase 0 — preliminary documentary audit

Date: 2026-12-14. Status: preliminary; no pinned source revision or runtime tests yet.

## Sources
- https://github.com/NousResearch/hermes-agent/blob/main/README.md
- https://github.com/NousResearch/hermes-agent/blob/main/CONTRIBUTING.md
- https://hermes-agent.nousresearch.com/docs/
- https://support.n8n.io/article/can-i-use-your-license-for-my-use-case
- https://github.com/n8n-io/n8n/blob/master/docs/backend/licensing.md
- https://docs.n8n.io/

Hermes documents persistent sessions, FTS5 recall, skill learning, provider abstraction, isolated subagents, scheduling, messaging adapters and extensible tools. Its README declares MIT; verify exact license and dependencies at pinned SHA. n8n documents restricted commercial use and separately licensed enterprise files. Independent behavioral reimplementation is proposed; legal review remains required.

## Audit work packages
Licensing; architecture; visual UX; workflow runtime; agent loop; providers; memory; context; tools; skills; plugins; MCP; hooks; goals and routines; multi-agent communication; Kanban; security; recovery; scalability; testing and portability.

## Acceptance matrix seed
| Capability | Proposed acceptance test |
|---|---|
| Visual workflow | Create, connect, save, reopen and execute typed nodes |
| Durable runtime | Crash and resume without duplicate committed effects |
| Agent identity | Separate model, instructions and permissions per agent |
| Memory | Recall across restart with tenant isolation |
| Skills | Version, test, approve and roll back a learned procedure |
| MCP/plugins | Discover and execute authorized tools; deny unauthorized calls |
| Goals/Kanban | Persist dependencies and resume bounded tasks |
| Approvals | Pause sensitive action until explicit approval |
| Gateway | Route authenticated events without cross-session leakage |
| Context | Enforce token budget and preserve critical instructions |
| Multi-agent | Delegate isolated tasks with bounded concurrency |
| Portability | Test Linux/macOS and mobile browser |

Expand every category into individually traceable requirements, with source SHA/path, observed behavior, license, priority, acceptance test and status. Do not claim complete parity until tested.

## Continuation

The initial audit above is retained as the baseline. The continuation records
[preflight](preflight.md), [pinned sources](sources.md), [n8n](n8n/README.md),
[Hermes](hermes/README.md), [functional parity](feature-parity/README.md),
[licensing](licensing/README.md), [executed tests](runtime-validation.md), the [threat model](security/threat-model.md) and
the [RADES checkpoint](../docs/rades/phase-0-state.json). See the checkpoint for
verification status and outstanding gates.
