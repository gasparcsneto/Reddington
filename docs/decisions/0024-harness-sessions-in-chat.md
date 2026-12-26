# ADR 0024 · Harness sessions in chat threads

Status: accepted for the consolidation branch (Phase 56). Approved by the owner
on 2026-12-26 with two conditions: a sandbox per session, and the permission
modes kept.

## Context

ADR 0005 keeps ACP out of the web process: "The ACP supervisor runs as a local
CLI. The web process exposes its bounded deterministic provider and pure
tools." That decision was written for the pinned Hermes route, where an
operator starts one reviewed program by hand.

The owner wants what a harness product offers: a coding harness (a CLI that
speaks the Agent Client Protocol on its standard streams) as a chat thread,
streaming its work, asking before it acts. Since Phase 53 the server can give a
piece of work its own folder, Linux user and namespaces. That is the boundary
ADR 0005 did not have.

## Decision

The web process may start an ACP harness for a chat thread, under these rules.

1. **The operator decides what can run.** Harnesses are defined in a JSON file
   named by `REDDINGTON_HARNESSES`, read once at start: an id, a name, an
   absolute program path with arguments, and the NAMES of environment variables
   it is given. A file that does not parse or validate stops the start. No API
   accepts a command, a path or a variable name. A model provider of kind `acp`
   refers to a harness by id; an id the file does not define runs nothing.
2. **One sandbox per thread.** The thread's id is the sandbox key. The harness
   runs as the sandbox's user, in its namespaces, with an environment that
   holds only `PATH`, `HOME`, `TMPDIR`, `LANG` and the named variables.
   `REDDINGTON_HARNESS_REQUIRE` names the lowest isolation accepted and
   defaults to `user`: a server that is not root starts no harness unless the
   operator sets `none`.
3. **One process per turn.** The harness is started for a turn and killed at
   its end, with whatever it left running. Continuity is the harness's own
   (`session/load`); when it has none, the thread's persona and the end of its
   transcript are sent as context.
4. **The client offers nothing.** `clientCapabilities` is empty: file and
   terminal requests from the harness are refused. What the harness does, it
   does as the sandbox's user.
5. **Permission modes stay.** Each thread has a mode: `plan` refuses every
   request, `manual` (the default) asks a person, `auto` lets reading and
   editing through and asks about the rest, `full_access` allows. Only one-time
   options are ever selected; a standing grant is never given.
6. **What a harness writes is data.** Its text is stripped of terminal codes,
   credential-shaped strings and the exact values of the variables it was
   given, and cut to what a chat message holds.
7. **Chat only.** Arena, eval suites, compare, crew, router and the workflow
   model node still refuse a provider of kind `acp`.

## What does not change

- The Hermes route of ADR 0005 and `docs/phase-1/hermes-acp-local-boundary.md`:
  `integrations/acp.py`, its pin, its bubblewrap profile and its operator CLI
  are untouched, and the id `hermes_acp` is reserved so that a harness file
  cannot stand in for it.
- The pending Hermes isolation gate is not closed by this decision. The sandbox
  is separation by Unix users and namespaces on one kernel.

## Consequences

- A permission request is the harness's cooperation, not a control: a harness
  that does not ask is limited only by the sandbox. The mode is a convenience
  for the person, the sandbox is the boundary.
- A variable given to a harness can be read by anything the harness runs. The
  operator chooses which keys to expose to which harness.
- With `REDDINGTON_HARNESS_REQUIRE=none` the harness runs as the server's user
  and can read what the server can. The operator accepts that by setting it.
- Closing the stream ends the turn: there is no background turn to return to.
- Git worktrees per thread, a prompt queue, recording beyond what the harness
  keeps, and several harnesses working one thread are not part of this.
