# Agents

A lean set of agent definitions for OpenPlay. They run the workflow in
[`AGENTS.md`](../../AGENTS.md) under the rules in [`CLAUDE.md`](../../CLAUDE.md).
This is deliberately small: a deep AI review on every change is costly and
varies between runs, so the project relies on `scripts/check` and CI for the
deterministic part and reserves agents for work that is read-heavy,
parallelizable, or genuinely risky.

| Agent | Does | Writes code? | Model |
|---|---|---|---|
| [explore](explore.md) | Read-only search across the workspace | no | sonnet |
| [plan](plan.md) | Turn a change into a written plan | no | inherit |
| [feature](feature.md) | Build one change in an isolated worktree | yes | inherit |
| [bugfix](bugfix.md) | Reproduce → fix the cause → re-run | yes | inherit |
| [review-risky](review-risky.md) | Second read of crypto/consent/signaling | no | inherit |
| [docs-sync](docs-sync.md) | Fix docs a change made wrong (`.md` only) | docs only | sonnet |

Rules when running several at once: one writer per file set, each in its own
git worktree with its own `CARGO_TARGET_DIR`; the orchestrator verifies every
returned branch and lets CI be the final word. See `AGENTS.md`.

To add or change an agent: keep the set small, give it a clear scope and a
stopping condition, and prefer `sonnet` for read-only/research agents and the
default model for agents that write or judge.
