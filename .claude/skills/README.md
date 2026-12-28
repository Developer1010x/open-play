# Skills

Slash commands that drive OpenPlay's workflow. Most start [agents](../agents/README.md) or do outward-facing work. All are person-only except `/op-two-machine`, which Claude may also run. They follow [`AGENTS.md`](../../AGENTS.md).


## Plan

| Command | Does | Who starts it |
|---|---|---|
| `/op-plan` | Turn an idea into an approved plan file before any code. Start of any non-trivial change. | person-only |
| `/op-challenge` | Argue against a plan before it is approved: the case against, a cheaper option, and KEEP / CHANGE / DROP. | person-only |
| `/op-design` | Design note or ADR with options for a larger or protocol/security change. | person-only |
| `/op-onboard` | Tour a crate with path:line and a first safe task, for someone new to it. | person-only |


## Build

| Command | Does | Who starts it |
|---|---|---|
| `/op-build` | Build one approved task in an isolated worktree, scope-checked, with real test output. | person-only |
| `/op-fix` | Fix a bug cause-first: reproduce, fix the cause, re-run the same reproduction. | person-only |
| `/op-tests` | Find untested behaviour and draft tests for it. | person-only |
| `/op-docs-sync` | Before a PR that changes behaviour, fix the docs it made wrong. | person-only |
| `/op-pr` | Draft the pull request title and body in the project's standalone format before opening a PR. | person-only |


## Check & ship

| Command | Does | Who starts it |
|---|---|---|
| `/op-review` | Review a diff across dimensions and return verified findings. Run before a PR, deeper for risky areas. | person-only |
| `/op-dep-check` | A Cargo dependency changed: confirm it exists, is GPL-compatible, has no known advisory, and is pinned. | person-only |
| `/op-release-check` | Go/no-go sheet for a release: what is PROVEN vs what a PERSON MUST CONFIRM. | person-only |
| `/op-two-machine` | Produce the tier-4 two-machine cast report. | Claude may run |
| `/op-merge-queue` | Merge several ready PRs one at a time, green-only and locked, re-resolving the shared-doc conflicts each merge creates. Person-only; merging is outward-facing. | person-only |


## Secure

| Command | Does | Who starts it |
|---|---|---|
| `/op-threat-model` | STRIDE model for a change touching consent, pairing, signaling, capture or the network surface. | person-only |
| `/op-crypto-audit` | Audit crypto and pairing constants against their specifications before a security release. | person-only |
| `/op-license-check` | Check GPL compatibility, vendoring attribution, and the FairPlay (receiver only, ported and credited) and no-private-key rules before a release or a vendoring change. | person-only |

