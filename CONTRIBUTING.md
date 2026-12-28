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
```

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
