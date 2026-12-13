---
name: op-build
description: Build one approved task in an isolated worktree, scope-checked, with real test output.
disable-model-invocation: true
---

Create a git worktree from `origin/master` and set a per-task `CARGO_TARGET_DIR`. Start the right writer (`rust-dev`, `pipeline-dev` or `protocol-dev`) with a disjoint file scope. When it returns, verify scope (`git diff --name-only`), re-run `scripts/check <crate>` in a clean dir, and report OUT OF SCOPE if it touched files it should not. A person reviews the diff before it merges.
