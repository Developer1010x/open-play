# Agents

A specialist set for OpenPlay, modeled on the Silora handbook's roster and adapted to this project's real risk areas: crypto and pairing, the consent gate, wire-protocol compatibility, GStreamer threading, cross-platform portability, GPL/DRM licensing, and Android (Kotlin/JSON) parity. They run the workflow in [`AGENTS.md`](../../AGENTS.md) under the rules in [`CLAUDE.md`](../../CLAUDE.md).

**Guardrails** ([`scripts/check-agents`](../../scripts/check-agents), run in CI with a `--self-test` that proves each rule still fails a bad tree): every agent names its `tools:` on one line (with none, Claude Code grants every tool); only the six build agents carry `Edit`/`Write`; reviewers are `Read, Grep, Glob` only; analysts add `Bash` to inspect the tree but cannot write; `researcher` is web-only; no agent may spawn sub-agents (`Agent` tool forbidden); models are `sonnet`, `haiku` or `inherit`. Running several at once: one writer per file scope, each in its own git worktree with its own `CARGO_TARGET_DIR`; the orchestrator verifies each returned branch and lets CI decide.

Skills in [`../skills/`](../skills/README.md) start these agents; shapes in [`docs/formats/`](../../docs/formats/README.md).


## Plan and facts

| Agent | Does | Writes? | Model |
|---|---|---|---|
| [planner](planner.md) | Draft a plan file for a non-trivial change: goal, approach, files touched and not touched, size, complexity, test tier, what is not being built | no | inherit |
| [fact-checker](fact-checker.md) | Check every path, symbol, command and version in a document against the live tree | no | inherit |
| [architect](architect.md) | Design note or ADR for a larger or protocol-level change: options, trade-offs, and a STRIDE sketch when it touches security | no | inherit |
| [threat-modeler](threat-modeler.md) | STRIDE threat model for a change touching consent, pairing, signaling, capture or the network surface | no | inherit |
| [researcher](researcher.md) | Answer one public question from the web and cite the URL | no | sonnet |
| [explore](explore.md) | Read-only search across the OpenPlay workspace | no | sonnet |


## Build (writers)

| Agent | Does | Writes? | Model |
|---|---|---|---|
| [rust-dev](rust-dev.md) | Build one task in a crate with tests, in an isolated worktree | yes | inherit |
| [pipeline-dev](pipeline-dev.md) | Build or change a GStreamer pipeline or encoder path in openplay-pipeline or openplay-capture, with tests | yes | inherit |
| [protocol-dev](protocol-dev.md) | Build or change wire messages and state machines in openplay-protocol, and the code that speaks them, with tests | yes | inherit |
| [debugger](debugger.md) | Fix a bug cause-first: reproduce, attribute the layer, fix the cause, re-run the same reproduction | yes | inherit |
| [test-writer](test-writer.md) | Draft missing tests for existing behaviour | yes | sonnet |
| [docs-editor](docs-editor.md) | Fix docs that a change made wrong | docs only | sonnet |


## Review a diff

| Agent | Does | Writes? | Model |
|---|---|---|---|
| [code-reviewer](code-reviewer.md) | Review a diff (Rust, and Kotlin under `android/`) for logic bugs, broken callers, unhandled Results and panics | no | inherit |
| [security](security.md) | Review a diff for secrets, unvalidated input, injection, unsafe deserialization and path traversal | no | inherit |
| [contribution-reviewer](contribution-reviewer.md) | Review a pull request as a contribution: its body against its diff, scope, claims with no proof, invented names, licence and docs | no | inherit |
| [crypto-reviewer](crypto-reviewer.md) | Review changes to pairing, SPAKE2, certificates or crypto constants | no | inherit |
| [consent-reviewer](consent-reviewer.md) | Review changes near the receiver's Allow/code gate | no | inherit |
| [protocol-reviewer](protocol-reviewer.md) | Review wire-format and state-machine changes for backward compatibility and PROTOCOL_VERSION correctness | no | inherit |
| [pipeline-reviewer](pipeline-reviewer.md) | Review GStreamer pipeline and encoder changes for threading, leaks, caps and encoder-unit mistakes | no | inherit |
| [portability-reviewer](portability-reviewer.md) | Review for platform gating, MSRV and cross-platform/clippy breakage | no | inherit |
| [license-reviewer](license-reviewer.md) | Review for GPL compatibility, vendoring attribution, and the FairPlay (receiver only, ported and credited) and no-private-key rules | no | inherit |
| [performance](performance.md) | Review for latency, unbounded buffers, blocked runtime/streaming threads and avoidable copies on the media path | no | inherit |
| [ui-reviewer](ui-reviewer.md) | Review egui UI changes for accessibility, touch targets, and never showing secrets on screen | no | inherit |
| [verifier](verifier.md) | Adversarially try to disprove one finding from another reviewer | no | inherit |


## Audit and operate

| Agent | Does | Writes? | Model |
|---|---|---|---|
| [appsec-auditor](appsec-auditor.md) | Defensive security audit of one crate or module, before a security-relevant release | no | inherit |
| [privacy-reviewer](privacy-reviewer.md) | Review that screen/audio content, keystrokes, clipboard and keys never reach logs or disk, and nothing leaves the LAN unasked | no | inherit |
| [android-parity](android-parity.md) | For a wire-protocol or message change, report what the Android (Kotlin/JSON) side must mirror to stay compatible | no | inherit |
| [issue-triage](issue-triage.md) | Triage one GitHub issue: likely crate, severity, whether it is reproducible from the report, and a draft reply | no | sonnet |
| [test-strategist](test-strategist.md) | Produce a test plan by risk for a change, mapped to the four tiers, with the exact commands | no | inherit |
| [ci-reviewer](ci-reviewer.md) | Review CI, packaging and workflow diffs (.github, packaging, flatpak) for correctness and safety | no | inherit |
| [release-notes](release-notes.md) | Write plain-English release notes from a commit list | no | haiku |

