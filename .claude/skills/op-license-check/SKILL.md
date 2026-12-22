---
name: op-license-check
description: Check GPL compatibility, vendoring attribution, and the FairPlay (receiver only, ported and credited) and no-private-key rules before a release or a vendoring change.
disable-model-invocation: true
---

Start `license-reviewer`. Confirm: every dependency and vendored tree is GPL-compatible and credited; `third_party/` is unmodified with `third_party/README.md` current; `fairplay.rs` has no callers; no private key material in `crates/`; Apple names only in labelled comparisons. Read `docs/crypto.md`.
