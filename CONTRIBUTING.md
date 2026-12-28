# Contributing to OpenPlay

Thanks for looking. OpenPlay is a screen-casting stack in Rust — AirPlay,
Miracast and a native WebRTC protocol — and it is early enough that there is
plenty of well-defined work available.

**New here? Start with [good first issues](https://github.com/Developer1010x/open-play/labels/good%20first%20issue).**

## In 60 seconds

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
sudo apt install libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  libgstreamer-plugins-bad1.0-dev gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav \
  gstreamer1.0-pipewire gstreamer1.0-plugins-base gstreamer1.0-nice \
  libpipewire-0.3-dev                              # Ubuntu/Debian
cargo build
cargo test --all
```

Other platforms and the full dependency list: [docs/install.md](docs/install.md).

## Before you push

CI runs these, and a formatting failure hides every lint finding behind it:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
sh scripts/check-docs        # a README.md in every folder, a //! header on every Rust file
```

`scripts/check` runs CI's main steps in CI's order (fmt, clippy, the agent and
docs checks, the tests, the cross-platform check, the release build);
`scripts/check <crate>` runs fmt, clippy and the tests for one crate and the
crates that depend on it.

## Read this first

The workflow rules (for people and AI tools) are in [AGENTS.md](AGENTS.md); it points to `CLAUDE.md` for what good code is. Reusable plan/test/PR shapes are in [docs/formats/](docs/formats/README.md).


Two documents will save you the most time:

- **[docs/architecture.md](docs/architecture.md)** — how the twenty-three crates fit
  together, and the conventions that are easy to break by accident.
- **[docs/contributing.md](docs/contributing.md)** — the full guide: CI job
  layout, platform gating, and how to test cryptography without fooling
  yourself.

If you are touching `openplay-airplay`, read
**[docs/crypto.md](docs/crypto.md)** before you start. It explains which parts
are known-broken and why, which will stop you debugging the wrong layer.

## What this project needs

Honest status lives in the [README](README.md#status-what-works-and-what-has-been-seen-working). The short version is that
all three casting paths (AirPlay, Miracast and OpenPlay/WebRTC) are connected to
the programs, none is finished, and none has been confirmed on the real hardware
or on a second machine.

Areas where help goes furthest:

| Area | Why it matters | Difficulty |
|---|---|---|
| Testing against real hardware | No test in this repo can substitute for an Apple TV or a Miracast dongle. Even a failure report is valuable | Easy |
| Documentation fixes | The docs are extensively cross-checked against source; keeping them true as code changes is ongoing | Easy |
| Trying OpenPlay between two machines | Approval code, sound and window capture have never been reported from a real setup | Easy |
| Sending AirPlay video over the encrypted channel | Without it, receivers that require authentication cannot be cast to | Medium |
| Sound with AirPlay or Miracast screen casts | Only OpenPlay screen casts carry sound today (AirPlay has audio-only "Sound Only") | Medium |
| Trying "Sound Only" and "Second Screen" (extend the desktop) | Sound Only is built, Second Screen partly; neither tried on real hardware. See the [roadmap](docs/roadmap.md) | Hard |
| macOS/Windows capture | Written, never verified | Medium |
| [AirPlay receiver](docs/airplay-receiver-design.md) | Let iPhones cast *to* Linux. Being built in Rust as a port of UxPlay, FairPlay included (decision of 22 Dec 2026 in docs/crypto.md) | Hard |

## Using AI tools

**AI tools are allowed.** You may write code, tests, docs, issues and PR text
with Claude Code, Copilot, Cursor, Gemini or any other tool. You do not have to
ask first, you do not have to label the PR, and you need no `Co-authored-by`
line for a tool. A change is judged by what is in it, not by how it was written.

What does not change:

- **You are the author.** The person who opens the PR answers for every line.
  Read what the tool wrote, understand it, and be ready to explain it in review.
  "The tool wrote that" is not an answer.
- **The same rules apply.** [AGENTS.md](AGENTS.md) (the workflow) and
  [CLAUDE.md](CLAUDE.md) (what good code is) are written for people and tools
  alike. Most tools read one of them by themselves; if yours does not, point it
  at `AGENTS.md`.
- **Nothing made up.** Tools invent function names, flags, crate names, test
  output and constants that look right. Open a definition before you call it,
  and paste only output from a command that really ran after the last edit. If
  something was not run, write `NOT VERIFIED` and why.
- **Only code you may give.** Contributions are GPL-3.0-or-later. Do not submit
  text a tool copied from another project unless its licence can be used under
  GPL-3.0-or-later and its credit is kept.
- **Keep secrets out.** Never paste a token, a private key, a pairing code or
  someone else's personal data into a tool, an issue or a PR.
- **Issues too.** A bug report written with a tool is welcome when the log and
  the steps come from a real run on your machine. A report of something nobody
  saw happen will be closed.
- **A maintainer decides the merge.** An agent's review helps you; it does not
  replace the maintainer's review.

## Issues and pull requests

**Issues** use a form, so that every report has what is needed to act on it.
[Choose one here](https://github.com/Developer1010x/open-play/issues/new/choose):

| Form | For | It asks for |
|---|---|---|
| Bug report | Something does not work as documented | which part, what happened, a `RUST_LOG=debug` log, version, platform, GStreamer version, the other device |
| Feature or improvement | Something OpenPlay should do | the problem, an approach if you have one, a check against the Status table |
| Test report | A run on a real desktop or between two machines | setup, what ran, the result, evidence, what was not tested, bugs found |
| Question or documentation problem | You are stuck, or a page is wrong or unclear | what you wanted to do, where you got stuck |

If none of the forms fits, a blank issue is still possible: say what you saw,
what you expected and how to reproduce it. One problem per issue, and look at
the open issues first. Take passwords,
pairing codes and private addresses out of a log before you paste it.

**Pull requests** use
[`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md), which
GitHub fills in when you open one. Keep every heading, in this order: *The
issue*, *Root cause*, *Duplicates*, *The fix*, *How it was verified*, *Why it
matters*, *Anything reviewers should know*. The body must stand alone: a
reviewer who never saw your chat or your terminal understands the change from
it. The **PR body headings** check fails a PR with a missing or empty heading;
run it yourself with `scripts/check-pr-body body.md`.

- One task, one branch (`feat/<you>-<what>` or `fix/<you>-<what>`), one PR,
  opened against `dev` (see "Branches" below). Never push to `dev`, `testing`
  or `master`.
- Title as in the history: `fix(receiver): ...`, `feat(android): ...`,
  `docs: ...`.
- A new folder needs a `README.md`, and a new Rust file a `//!` header;
  `scripts/check-docs` fails CI without them.
- A maintainer reviews and squash-merges into `dev`.
  [CODEOWNERS](.github/CODEOWNERS) asks the right people by itself.

### Branches

Code goes one way:

```
your branch  →  dev  →  testing  →  master
```

| Branch | What it is | How code gets in |
|---|---|---|
| `dev` | Where work lands first. Start your branch from it. | A pull request from your branch, squash-merged when the checks are green. |
| `testing` | What is tried by hand before a release. (The nightly build is still made from `master`.) | Only from `dev`, by `scripts/promote testing`. |
| `master` | What is released. A release tag is accepted on `master` only. | Only from `testing`, by `scripts/promote master`. |

So a contributor needs to know one thing: **open the pull request against
`dev`.** A pull request from a feature branch into `testing` or `master` fails
the *Promotion path* check (`scripts/check-promotion`).

The three branches are one line of commits: `master` is behind `testing`, and
`testing` is behind `dev`. A promotion moves a branch forward along that line,
so the commit that was tested is the commit that lands, with the same id. For
maintainers:

```bash
scripts/promote testing            # opens the pull request dev -> testing; CI runs on it
scripts/promote testing --apply    # when it is green: moves testing forward
scripts/promote master             # the same, testing -> master
scripts/promote master --apply
```

Do not press GitHub's merge button on a promotion pull request. Squash and
rebase both make new commits, and after that the branches no longer share a
line. A fix for something found on `testing` is a normal pull request into
`dev`, promoted again; nothing is committed to `testing` or `master` directly.

## Review agents

The repo ships reviewers that you can run on your own change before you open a
PR. They are in [`.claude/agents/`](.claude/agents/README.md), and the commands
that start them are in [`.claude/skills/`](.claude/skills/README.md). With
Claude Code in this repo, type:

| When | Command | What you get |
|---|---|---|
| New to a crate | `/op-onboard` | A tour with `path:line` and a first safe task |
| Before a change that is not small | `/op-plan` | A plan file to agree on first |
| A bug | `/op-fix` | Reproduce, fix the cause, re-run the same reproduction |
| Your change made a doc wrong | `/op-docs-sync` | The doc fixes |
| Before you open the PR | `/op-review` | Findings from the reviewers, the serious ones checked by a second agent |
| The PR text | `/op-pr` | Title and body in the template |

`/op-review` always starts `code-reviewer` and `security`, and
`contribution-reviewer` for a PR: it compares the PR body with the diff and
looks for claims with no proof, invented names, licence problems and missing
docs. By what the diff touches it adds `crypto-reviewer`, `consent-reviewer`,
`protocol-reviewer`, `pipeline-reviewer`, `portability-reviewer`,
`license-reviewer`, `performance`, `ui-reviewer`, `privacy-reviewer`,
`ci-reviewer`, `android-parity` and `fact-checker`.

The reviewers do not change your files: none of them has an edit tool, and
`scripts/check-agents` enforces that in CI (`android-parity` and `fact-checker`
may run commands to look at the tree). `/op-fix` and `/op-docs-sync` are
different: they start agents that write. Findings are advice: fix what is
real, and say in the PR what you did not fix and why.

With another tool, give it the reviewer's file from `.claude/agents/` and your
diff; each file is a plain Markdown prompt.

For maintainers, `issue-triage` drafts the reply to a new issue (area, kind,
whether it can be reproduced, duplicates) and posts nothing.

## Ground rules

**Open an issue before a large change**, so the approach can be agreed before
you write code. Small fixes can go straight to a PR.

**Say what you verified.** "Ran `cargo test --all`, and checked the Windows path
of `openplay-capture` with
`cargo check -p openplay-capture --target x86_64-pc-windows-msvc`" is worth more
than a confident description (a cross-target check only works for crates with no
C dependencies, see [docs/contributing.md](docs/contributing.md#ci-jobs)). If you could not test something, say that instead — an
honest gap is fine, an unstated one is not.

**Do not invent constants.** This codebase has already shipped fabricated
cryptographic values that looked plausible and passed their own tests. If you
cannot verify a value against a specification or a working implementation, leave
it unimplemented with a warning rather than guessing. See
[docs/crypto.md](docs/crypto.md).

**No CLA, no copyright assignment.** Contributions are under
[GPL-3.0-or-later](LICENSE), same as the project.

Questions are welcome as issues. "I tried to do X and got lost at Y" is a
legitimate issue and usually means the documentation is at fault.
