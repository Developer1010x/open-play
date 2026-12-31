# Contributing

Open an issue before starting a feature or a non-obvious fix, so the approach
can be agreed first. Pull requests should be focused and describe what changed
and why.

The formats for issues and pull requests, the rules for using AI tools (they are
allowed) and the review agents you can run on your own change are in
[CONTRIBUTING.md](../CONTRIBUTING.md). This page is the longer guide to the
commands, the CI jobs and the conventions.

## Setting up

See [install.md](install.md) for the system dependencies — the GStreamer
development packages are required to build, and on Linux so are the PipeWire
headers; `xdg-desktop-portal` and a backend are needed at runtime.

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
cargo build
```

One dependency will bite you at *test* time rather than build time: the `nice`
GStreamer plugin. `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` asserts it
is installed before doing anything, because without it `webrtcbin` builds fine
and then refuses every pad request. Check with `gst-inspect-1.0 nice`, and
install `gstreamer1.0-nice` (Debian/Ubuntu), `libnice-gstreamer1` (Fedora) or
`libnice` (Arch) if it is missing. See
[install.md](install.md#the-nice-plugin-specifically).

## The commands CI runs

Run `scripts/check` before you push. It runs CI's main steps in CI's order, says
which ones your machine has to skip, and stops at the first failure.
`scripts/check <crate>` runs fmt, clippy and tests for one crate and everything that
depends on it (see
[features-map.md](features-map.md#how-to-change-one-module-without-breaking-the-rest)).

By hand, the main steps are these. CI adds `--locked`, so commit `Cargo.lock` when a
manifest changes.

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
cargo build --release
sh scripts/check-docs        # a README.md in every folder, a //! header on every Rust file
sh scripts/check-agents      # the agent and skill definitions
```

CI also runs four quick checks that `scripts/check` does not: `sh
scripts/check-beta-labels`, `sh scripts/regression --list`, `sh
scripts/test-two-machine-test` and `sh scripts/test-only-unstarted-jobs`. The test job
runs `scripts/gen-playfair-tables --check` and `scripts/gen-srp-group --check` too.

Two notes worth knowing:

**Formatting gates linting.** `cargo fmt --check` runs first, so a formatting
failure hides every clippy finding behind it. This is how a batch of clippy
errors sat undiscovered in this repository — the fmt step had never passed.

**Clippy needs every target to compile.** `--all-targets` includes test targets,
and clippy cannot lint a target that fails to build. It also stops scheduling
work once a crate fails, so a reported error count is a floor, not a total. If
you fix a compile error, re-run clippy before assuming you know how much is
left.

### Running a subset

```bash
cargo test -p openplay-protocol
cargo test -p openplay-airplay
cargo test -p openplay-protocol test_serialize_session_request   # single test
cargo clippy -p openplay-miracast --all-targets --all-features -- -D warnings
```

Two integration tests cover the OpenPlay path end to end in one process, and stand
in for a second machine:

```bash
cargo test -p openplay-signaling --test loopback      # TLS + WebSocket + keepalive
cargo test -p openplay-pipeline  --test webrtc_loopback   # two webrtcbins, video and sound
```

The second needs GStreamer at runtime, including the `nice` plugin. The first
needs neither.

## Branches

There is one long-lived branch, `master`. A pull request goes straight into
`master`, and releases are cut from it. The rules are in
[`CONTRIBUTING.md`](../CONTRIBUTING.md#branches). CI runs for a pull request
into `master` and for a push to `master`.

## CI jobs

| Job | Runs on | Covers |
|---|---|---|
| `Check & Lint` | ubuntu-24.04 | `fmt --check`, then `clippy -D warnings`, then the repository's own checks: agents, docs, beta labels, the regression list, and the self-tests of the scripts |
| `Test (ubuntu-24.04)` | ubuntu-24.04 | the generated AirPlay constants against UxPlay's C, then `cargo test --all` |
| `Cross-platform check (macos-15 / windows-2022)` | macos-15, windows-2022 | `cargo check --locked --all-targets` on the portable crates; macOS also checks `-pipeline`, `-sender`, `-receiver` and `-app` |
| `Windows build and test` | windows-2022 | `clippy -D warnings` and `cargo test --all` on every crate, with the GStreamer version the Windows installer ships; packs the NekoDrop plugin |
| `MSRV (1.88.0)` | ubuntu-24.04 | `cargo check --locked --all-targets` on the same crates, on the oldest toolchain that can build them |
| `Dependency audit (advisories / bans licenses sources)` | ubuntu-24.04 | `cargo deny check` against [`deny.toml`](../deny.toml) |
| `Build Release` | ubuntu-24.04 | `cargo build --release`, uploads binaries and the `.deb`; runs only after `Check & Lint` and `Test` pass |

These are the jobs of `ci.yml`. `pr-body.yml` fails a pull request whose body misses a
heading of the template, and `android-core.yml` and `android-app.yml` run when their
files change. Every workflow is described in
[`.github/workflows/README.md`](../.github/workflows/README.md). The checks a pull
request must pass before `scripts/merge-green` or branch protection lets it in are
listed in `scripts/required-checks`.

CI also runs every Monday, because a new advisory or a new stable Rust can break
`master` without a commit. If `Dependency audit (advisories)` fails on a pull
request that changed no dependency, the advisory is new: fix it in its own pull
request. Every advisory we accept is in `deny.toml` with the reason and what would
let us remove it.

The cross-platform and MSRV jobs share one crate selection, expressed as
`--workspace --exclude openplay-pipeline --exclude openplay-sender --exclude
openplay-receiver --exclude openplay-app` rather than as a list of names. That matters: a **new crate
is covered automatically**, and only a crate that needs GStreamer or PipeWire
should ever be added to the exclusions. Today the selection is every member
except `-pipeline`, `-sender`, `-receiver` and `-app`. The MSRV job needs no system packages
at all, which makes it the cheapest job here.

**The Linux jobs' system packages come from `.github/actions/linux-deps`, and it
installs two kinds of package that are not interchangeable.** A `-dev` package
supplies the pkg-config file and headers a `*-sys` crate links against; the
runtime plugin package supplies the `.so` GStreamer loads from its registry.
Neither substitutes for the other, and `libgstreamer-plugins-bad1.0-dev` and
`gstreamer1.0-plugins-bad` really are different packages with the same job on
opposite sides of the divide.

So there are two things to check whenever `openplay-pipeline` changes: that the
action installs headers for every `gstreamer-*` binding a crate declares, and
that it installs the runtime plugins any test calling `gstreamer::init()` will
look for. A missing `-dev` package fails the build; a missing plugin fails at
`ElementFactory::make()` with a `MissingElement` error, which is the failure that
passes on your machine and not on CI, or the reverse. The action's header
comment records which element comes from which package and why each is there —
read it before adding or removing a line.

`docs/install.md` and that list answer different questions and must not be
trimmed to match each other: this file's list is what CI needs to compile and
run `cargo test --all`, while `install.md` is what a user needs to *run* the
app, which is more.

`openplay-pipeline`, `-sender`, `-receiver` and `-app` need GStreamer. They are built and
tested on Linux and Windows, and compile-checked on macOS. The Windows job gets
GStreamer from `.github/actions/windows-deps`. No job can capture a real screen
or cast between two machines, so say in the PR what you tried by hand.

You cannot substitute `cargo check --target` from Linux for those runners:
`ring` and `aws-lc-sys` compile C that a Linux `cc` will not build for macOS or
Windows hosts, so the run fails for reasons unrelated to your change. It *is*
valid for crates with no C dependencies, which is how the `openplay-capture`
Windows break was reproduced locally.

## Platform-gated code

Miracast Wi-Fi Direct and PipeWire capture are Linux-only. Gating a module in
`lib.rs` is not sufficient:

- gate the `mod` declaration
- gate every `use` of it, **including imports only the gated code needs** —
  otherwise the fix trades a hard error for unused-import warnings, which are
  errors under `-D warnings`
- gate every caller, and give non-Linux a sensible branch where the UI would
  otherwise silently do nothing

To check the non-Linux path of a C-dependency-free crate without a Mac,
temporarily rewrite the cfg value to one that never matches and lint with the
resulting noise suppressed:

```bash
sed -i 's/target_os = "linux"/target_os = "notlinux"/g' crates/protocols/openplay-miracast/src/*.rs
cargo clippy -p openplay-miracast --all-targets --all-features -- -D warnings -A unexpected_cfgs
# revert when done
```

## Conventions

**Workspace dependencies.** Every internal crate reference uses
`{ workspace = true }`. Path mappings live once in the root `Cargo.toml`. When
adding or moving a crate, edit only the root manifest.

**Never hardcode an encoder.** Use `probe_best_encoder()`. The only bypass is
the `force_sw_encode` config flag, handled in `select_encoder()`.

**Raise `PROTOCOL_VERSION` when the wire format or handshake changes** in a way
old builds cannot handle. It is in `openplay-common` and is now 3.

**Status text from a cast** must not contain "ended", "failed", "stopped" or
"error" while the cast is alive. The sender UI takes those words as the end of
the cast.

**Session status flows over channels**, not return values — see
[architecture.md](architecture.md#session-events-travel-over-channels).

**Config is validated after CLI overrides**, not only at load. If you add a flag
that overrides a config field, make sure `validate()` still runs after it.

**The MSRV is 1.88.** `rust-version` in the root `Cargo.toml` and the `MSRV` CI
job (pinned to `1.88.0`) agree; change them together. The locked dependency tree
does not resolve on older toolchains, for the reasons recorded in the comments in
both files.

## Testing crypto

Read [crypto.md](crypto.md) first if you are touching `openplay-airplay`.

The short version: a round-trip test that runs both sides of a handshake proves
the two sides agree with each other, not that either is correct. Both the
original SRP and the current FairPlay code pass their own round-trip tests while
being unable to talk to any real device. When you add crypto, pin the
*constants* and their properties separately from the protocol flow, and prefer
checking against an independently written implementation over checking against
yourself.

If you cannot verify a constant against a specification or a working
implementation, do not invent one. Leave it unimplemented with a warning.

## Areas where help is useful

The single most valuable contribution right now needs no Rust at all: **run a
cast and report what happened.** Every protocol path is connected, and none has a
full record from real devices.

- Running an OpenPlay cast between two real machines, or on an Android phone, and
  reporting the result with the logs of both ends
  ([two-machine-test.md](two-machine-test.md))
- Sending AirPlay video over the encrypted channel, see
  [#66](https://github.com/Developer1010x/open-play/issues/66) (pairing itself is
  reported working against a Mac in [#27](https://github.com/Developer1010x/open-play/issues/27))
- Testing against real AirPlay and Miracast hardware — no test in this repo can
  substitute for a dongle or an Apple TV
- Reviewing the approval code design, see
  [crypto.md](crypto.md#the-approval-code)
- Wiring `SenderStateMachine` and `ReceiverStateMachine` into the two session
  loops, which currently enforce ordering by hand
- Sound with AirPlay or Miracast screen casts
- "Second Screen" on Windows, computer sound from a Mac, and "Sound Only" from
  Windows, a Mac and Android. See [roadmap.md](roadmap.md)
- Trying screen capture on Windows. GStreamer's own element is used and no test covers
  it
- Miracast receiver support
- Testing AirPlay receiving with real Apple devices (see
  [airplay-rust-receiver.md](airplay-rust-receiver.md))
- Trying the Flatpak, the `.dmg` and the Windows installer on clean machines, and
  packages for Homebrew, Winget and AUR

FairPlay is ported from UxPlay for the Rust AirPlay receiver only (decision of
22 December 2026 in [crypto.md](crypto.md)). Every value must match UxPlay's C
byte for byte in a test; a PR with values typed in or derived by hand will be
closed.
