# Formats

Reusable shapes for planning, testing and reviewing OpenPlay changes. They keep
work from four people and several AI sessions comparable. Use the smallest one
that fits — a one-line fix needs none of them.

| Format | When | File |
|---|---|---|
| Plan | A multi-file, risky or irreversible change, before code | [plan.md](plan.md) |
| Test report | A tier-3 or tier-4 run (real desktop, or two machines) | [test-report.md](test-report.md) |
| Go/no-go sheet | Before a release tag: every row PROVEN or PERSON TO CONFIRM | [go-no-go.md](go-no-go.md) |
| Pull request | Every PR | [`.github/PULL_REQUEST_TEMPLATE.md`](../../.github/PULL_REQUEST_TEMPLATE.md); `scripts/check-pr-body` and the *PR body* CI job fail a body with a missing or empty heading |

The workflow these fit into is in [`AGENTS.md`](../../AGENTS.md); what good code
is, in [`CLAUDE.md`](../../CLAUDE.md); the agents that use them, in
[`.claude/agents/`](../../.claude/agents/README.md).
