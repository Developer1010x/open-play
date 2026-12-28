---
name: op-pr
description: Draft the pull request title and body in the project's standalone format before opening a PR.
disable-model-invocation: true
---

Fill `.github/PULL_REQUEST_TEMPLATE.md` for the current change so a reviewer who never saw the chat understands it. Keep every heading in order: The issue, Root cause, Duplicates (check open PRs first, link or "none found"), The fix (files, and reused code as `path:line`), How it was verified (the exact commands and real output; mark what is NOT verified), Why it matters, and reviewer notes (platform gating, crypto/consent/signaling, PROTOCOL_VERSION, new dependencies). Write `TO FILL` where a fact is unknown rather than guessing. The PR goes against `dev`. Do not open the PR yourself — a person does that and merges.
