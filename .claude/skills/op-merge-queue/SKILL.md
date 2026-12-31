---
name: op-merge-queue
description: Merge several ready PRs one at a time, green-only and locked, re-resolving the shared-doc conflicts each merge creates. Person-only; merging is outward-facing.
disable-model-invocation: true
---

Land a batch of ready pull requests into `master` in order, without merging anything unproven.

1. `scripts/merge-green <n>...` merges each PR only when GitHub says MERGEABLE and every CI check passed, locked to the tested commit. It skips the rest.
2. After a merge, the others usually re-conflict on shared docs (`docs/features-map.md`, `docs/REQUIREMENTS.md`). For each: in that PR's worktree, `git merge origin/master`, then `scripts/resolve-union-conflicts docs/features-map.md` (and REQUIREMENTS) for rows both sides added. A **real code conflict** (two settings in one struct, a duplicate requirement id) is resolved by hand and re-tested — never with the union script.
3. Push the resolved branch, wait for CI, and merge-green it. Repeat until the batch is in.

Rules: never merge on a failing or pending check; never merge past a conflict you have not understood; a person authorizes the batch. Do not merge another person's PR without their say-so.
