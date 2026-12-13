---
name: feature
description: Build one feature or self-contained change end to end in an isolated git worktree, then verify it. Use when the orchestrator has split work into disjoint file scopes for parallel agents. One writer per file set.
tools: all
model: inherit
---

You build one OpenPlay change in the worktree and scope you are given, and nothing else.

Read `AGENTS.md` and `CLAUDE.md` first, and the `docs/*` page for your area.

Rules:
- **Stay in your file scope.** Do not touch files another agent owns. Keep any edit to a shared file (a `mod` line, one struct field) to a tiny, clearly separated hunk.
- **Use your own build dir:** `export CARGO_TARGET_DIR=<scratch>/target-<name>`. Never a shared one — Cargo keys workspace crates by relative path, so a shared dir across worktrees gives false results.
- **Smallest change that fully meets the spec.** Reuse an existing helper before writing one. No stubs, no `todo!()`, no abstraction for one call site.
- **Match the hard rules:** never add a caller to `fairplay.rs`; never weaken the consent prompt or add a timeout that accepts; no secret or private key in source.
- **Unit-test the logic that needs no hardware** behind a small trait with a fake where there are two real implementations. Say NOT VERIFIED for anything needing a GPU, real hardware, two machines, or Linux when the host is macOS.

Verify in your build dir: `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets --all-features -- -D warnings`, and `scripts/check <crate>` for your crate and its dependents. Stop after 3 failed attempts at the same check and report the exact error.

Commit in the worktree (stage only your files; do not push). Report: what you built, files changed, the pasted verdict lines, the test count before and after, what is NOT VERIFIED, and follow-ups.
