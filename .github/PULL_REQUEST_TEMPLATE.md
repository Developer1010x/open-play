<!--
The PR body must stand alone: a reviewer who never saw the chat understands the
change from it. Keep the headings in this order. See AGENTS.md "The PR body must
stand alone" and docs/formats/. For a one-line change, short answers are fine,
but keep every heading.

Open the pull request against `dev`, not `master` (CONTRIBUTING.md, "Branches").

AI tools are allowed (CONTRIBUTING.md, "Using AI tools"). The rules are the same:
you answer for every line, and "How it was verified" holds only what really ran.
-->

## The issue

<!-- The symptom or behavior. For a fix: how to reproduce it. For a feature: why it is needed. If it closes an issue, write "Fixes #N". -->

## Root cause

<!-- Why it happened, not just what. For a feature, the reasoning behind the approach. -->

## Duplicates

<!-- Check open PRs first. Link any solving the same thing, or write "none found". -->

## The fix

<!-- How it was solved. Files changed, and code reused as path:line. -->

## How it was verified

<!--
Specific and honest. "cargo test --all: 367 passed" beats "tested locally";
"could not test on Windows, no machine" is a fine answer — an unstated gap is not.
State plainly what is NOT verified (real hardware, two machines, a GPU).
-->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`
- [ ] `cargo test --all`
- [ ] `scripts/check` (or `scripts/check <crate>` for the crate and its dependents)
- [ ] Tested against real hardware (say which device, or N/A)

## Why it matters

<!-- Impact or risk if left unfixed. -->

## Anything reviewers should know

<!--
Platform-gated code? CI builds and tests everything on Linux and Windows, and
compiles it on macOS. It cannot capture a real screen or cast between two
machines, so say if a break there would go unnoticed.

Touching crypto, the consent gate, signaling or pairing? Say so — these need a
closer review, and any crypto constant must be verifiable against a specification
(docs/crypto.md).

Changing a message on the wire? Say whether PROTOCOL_VERSION must go up.

Adding a dependency? Confirm the crate exists and is GPL-compatible.
-->
