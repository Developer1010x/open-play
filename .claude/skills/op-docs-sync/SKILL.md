---
name: op-docs-sync
description: Before a PR that changes behaviour, fix the docs it made wrong.
disable-model-invocation: true
---

Start `docs-editor`. It edits only `.md`/README files, fixes only what the change made wrong, and verifies every path it writes. Reports the lines changed.
