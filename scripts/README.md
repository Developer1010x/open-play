# scripts

Helper scripts for checking, building, testing and releasing. Each line below is taken from the comment block at the top of the script; open the script for its options. They are run from the repository root, for example `scripts/check`.

## Checks

| Script | What it does |
|---|---|
| `check` | Runs what CI runs, in CI's order; with a crate name, fmt, clippy and tests for that crate and the crates that depend on it. Mirrors `.github/workflows/ci.yml`. |
| `check-agents` | Validates the agent and skill definitions in `.claude/` against the guardrails in `AGENTS.md`. `--self-test` proves each rule still fails a bad tree. |
| `check-docs` | Checks that every folder with a tracked file has a `README.md` and every Rust file under `crates/` and `tools/` has a `//!` header. `--self-test` proves each rule still fails a bad tree. |
| `check-beta-labels` | Checks the feature-label table in `docs/qa/beta-labels.md`. Has a `--self-test`. |
| `check-pr-body` | Checks that a pull request body has every required heading with real text under it. Run by `.github/workflows/pr-body.yml`. |
| `test-check-pr-body` | Self-test for `check-pr-body`: proves it still rejects what it exists to reject. |
| `only-unstarted-jobs` | Reads the JSON of a workflow run's jobs on stdin and exits 0 only when every job that did not succeed never got a runner. Used by `.github/workflows/rerun-unstarted.yml`. |
| `test-only-unstarted-jobs` | Self-test for `only-unstarted-jobs`. |
| `regression` | Runs the regression tests listed in `docs/qa/regression-tests.txt` one by one and names the bug each protects; `--list` only checks that every listed test still exists. |
| `android-api-check` | Python. Fails if compiled JVM classes use a Java API that Android lacks at the minimum SDK, using the SDK's `api-versions.xml` and `javap`. |

## Builds and generated files

| Script | What it does |
|---|---|
| `build-uxplay` | Builds the vendored UxPlay (`third_party/uxplay`) into `target/uxplay/` with CMake, from a copy with the patches in `patches/uxplay/` applied. |
| `android-jni-build` | Cross-builds the Rust libraries the Android app loads into `android/app/src/main/jniLibs/<abi>/`. Needs the NDK and the Rust Android targets. |
| `flatpak-sources` | Generates `flatpak/cargo-sources.json` from `Cargo.lock`, so the Flatpak build has every crate offline. |
| `gen-playfair-tables` | Python. Extracts the FairPlay tables from UxPlay's C source into `crates/protocols/openplay-airplay-rx/src/fairplay/tables.rs`; `--check` exits 1 if the file is out of date. |
| `gen-srp-group` | Python. Extracts UxPlay's SRP-6a group from its C source into Rust; `--check` exits 1 if the file is out of date. |

## Android interop runs

Each runs Rust and Kotlin code against each other on one machine, over loopback.

| Script | What it does |
|---|---|
| `android-net-interop` | The Rust sender client (`pinned_probe`) against the Kotlin signaling server in `android/core-net`, with the right and a wrong fingerprint. |
| `android-pairing-interop` | A Rust sender's approval handshake (`pairing_probe`) against the Kotlin receiver and gate, with the pairing library behind JNI. |
| `android-reach-interop` | The Kotlin Reach client (`android/core-reach`) against the Rust relay (`tools/openplay-relay`) and the Rust Reach client. |
| `android-share-interop` | The Android sender's approval handshake (`android/core-sender`) against the Rust receiver (`receiver_probe`). |

## Two-machine test

| Script | What it does |
|---|---|
| `two-machine-test` | Gathers, from one machine, the facts a two-machine cast report needs, as one block to paste. Options check the peer's port, summarize a log, and report on a Tailscale link. |
| `test-two-machine-test` | Self-test for `two-machine-test --tailscale`, with a fake `tailscale` and no network. |

## Pull requests and releases

| Script | What it does |
|---|---|
| `merge-green` | Squash-merges pull requests into `dev` one at a time, only when every CI check passed on the current head and GitHub reports no conflict. Needs `gh`. Its header says a person runs it, not an AI unasked. |
| `resolve-union-conflicts` | Python. Resolves git conflict blocks by keeping both sides, for doc tables where both sides added rows. Not for code conflicts. |
| `protect-branch` | Shows the branch protection that would be set for `dev`, `testing` or `master`; sets it only with `--apply`. A person's decision. |
| `check-promotion` | Checks that a pull request goes branch → `dev` → `testing` → `master` and no other way. Has a `--self-test`. Run by `.github/workflows/promotion.yml`. |
| `required-checks` | Not a script: the names of the checks a commit must pass, one per line. Read by `protect-branch` and `promote`. |
| `promote` | Opens the pull request `dev` → `testing` or `testing` → `master`, and with `--apply` moves the branch forward once every check on it is green. Needs `gh`. A person runs it. |
| `release-check` | Says whether a release tag can be cut now and what is still manual. It only reads; it never creates or pushes a tag. |
| `release-notes` | Prints draft release notes for a version: the `CHANGELOG.md` section, then the subjects of the commits since the previous tag. |
| `verify-release` | Downloads a GitHub Release's files into a temporary folder and checks them against the attached `SHA256SUMS`. |

See [../README.md](../README.md) for the project, and [`docs/contributing.md`](../docs/contributing.md) and [`docs/releasing.md`](../docs/releasing.md) for when to run these.
