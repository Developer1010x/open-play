---
name: op-dep-check
description: A Cargo dependency changed: confirm it exists, is GPL-compatible, has no known advisory, and is pinned.
disable-model-invocation: true
---

For each added or changed dependency: confirm the crate name actually exists on crates.io (a hallucinated name is a supply-chain hole); check its licence is GPL-3.0-compatible; note any known advisory; confirm it is in the lockfile and referenced `{ workspace = true }`. Prefer stdlib or a crate already in the tree. Start `license-reviewer` for the licence call.
