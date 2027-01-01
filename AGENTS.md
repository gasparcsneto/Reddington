# Reddington engineering rules

Work on branches and draft PRs; never merge or modify main directly. Phase 0 precedes implementation. Record upstream commit SHAs, evidence, licenses, behavioral specifications and acceptance tests. Do not copy n8n source or assets; separate behavioral research from independent implementation. Hermes reuse requires per-file license and dependency review. Never publish secrets or personal data. Use bounded retries, persistent progress, explicit blockers, and CI on exact commit SHA. No unsupported claims of parity or benchmark performance. Require human approval for license choice and release.

## Integration into the Studio consolidation branch

The owner authorizes marking this agent's own draft PRs ready and merging them only into `consolidate/v0.1-editor`. The same authorization covers the ordered integration of #442, #443, #444 and #445. The existing default is to develop in draft PRs until all gates are met.

Before promotion, verify that every required CI run passed on the exact candidate SHA, the candidate still matches the current integration base, dependencies are integrated, acceptance is evidenced, and there are no material security issues or conflicts. As the final pre-merge step, review the PR conversation, submitted reviews and inline comments. Preserve platform approval controls if a specific approval is required. Use a merge commit and verify the integrated tree and RADES checkpoint.

This authorization is limited to the consolidation branch. The existing restrictions on `main`, releases, tags, costs, license, architecture and the original RADES operational gates remain in force.
