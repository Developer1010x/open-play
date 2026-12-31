# OpenPlay documentation

Three groups: [using OpenPlay](#using-openplay), [working on
OpenPlay](#working-on-openplay), and [design notes and
records](#design-notes-and-records). The first two describe version 1.0.0. The
third keeps what was planned, measured or tried at a date, and is not rewritten.

| If you want to… | Read |
|---|---|
| Share a screen, sound or files | [user-guide.md](user-guide.md) |
| Install it | [install.md](install.md) |
| Find out why it does not connect or shows nothing | [troubleshooting.md](troubleshooting.md) |
| Understand the code | [architecture.md](architecture.md) |
| Send a pull request | [contributing.md](contributing.md) |
| Package it, or cut a release | [packaging.md](packaging.md), [releasing.md](releasing.md) |
| Touch anything cryptographic | [crypto.md](crypto.md) |

**What works is said in one place:** the Status section of the
[README](../README.md). *Built*
means the code is there and tested in one process. *Tried* means a person ran it,
and the text says on what. Read the README's
[Security model](../README.md) before you use a receiver on a
network you do not trust.

## Using OpenPlay

- **[user-guide.md](user-guide.md)**: every feature, step by step.
- **[install.md](install.md)**: what to install on each system, building from
  source, and what each system can do.
- **[configuration.md](configuration.md)**: every `config.toml` key, the command
  line options that override it, and logging.
- **[troubleshooting.md](troubleshooting.md)**: capture, encoder, discovery and
  per-protocol problems.
- **[reach.md](reach.md)**: sharing between two networks, over a VPN or through a
  relay you run (experimental).
- **[local-send.md](local-send.md)**: letting another program on the same computer
  ask to Quick Send files: the switch, the question, and the protocol.
- **[two-machine-test.md](two-machine-test.md)**: how to try a cast between two
  machines and report it.

## Working on OpenPlay

- **[contributing.md](contributing.md)**: setup, the commands, the CI jobs and the
  conventions. Issues, pull requests and the rules for AI tools are in
  [CONTRIBUTING.md](../CONTRIBUTING.md); the workflow is in
  [AGENTS.md](../AGENTS.md).
- **[standards.md](standards.md)**: what every change has to meet.
- **[architecture.md](architecture.md)**: the crates, the casting paths, and the
  patterns that are easy to break.
- **[protocols.md](protocols.md)**: Miracast, AirPlay, and the OpenPlay messages
  and data channels.
- **[crypto.md](crypto.md)**: the certificate, the code, pairing with AirPlay
  devices, and the dated FairPlay decisions.
- **[testing.md](testing.md)**: the four test tiers and the commands.
- **[features-map.md](features-map.md)**: for each feature, where its code lives,
  what it must not touch, and what is proven.
- **[packaging.md](packaging.md)**: the `.deb`, Flatpak, `.dmg` and Windows
  installer, and the D-Bus setup of Wi-Fi Direct.
- **[releasing.md](releasing.md)**: how a version gets out.
- **[roadmap.md](roadmap.md)**: what is done, and what is open after 1.0.0.
- **[REQUIREMENTS.md](REQUIREMENTS.md)**: purpose, users, and each requirement with
  its state.
- **[DESIGN.md](DESIGN.md)**: a one-page overview and the main trade-offs.
- **[formats/](formats/README.md)**: the shape of a plan, a test report and a
  go/no-go sheet.

The Android app has its own guide: [android/README.md](../android/README.md).

## Design notes and records

Read the status line at the top of each file first. A note may describe parts that
were built differently, or not at all.

- **[airplay-rust-receiver.md](airplay-rust-receiver.md)**: OpenPlay's own AirPlay
  receiver in Rust: the plan and the record of what is done.
- **[airplay-receiver-design.md](airplay-receiver-design.md)**: the earlier design
  for receiving AirPlay on Linux, kept for its protocol notes.
- **[uxplay-wiring.md](uxplay-wiring.md)**: how the receiver starts the vendored
  UxPlay, and the runs with an iPhone.
- **[android-receiver-design.md](android-receiver-design.md)**: the design of the
  Android phone and board apps.
- **[browser-sender.md](browser-sender.md)**: presenting from a web browser. A
  spike only, not built.
- **[live-captions-design.md](live-captions-design.md)**: on-device captions of a
  cast's sound. In no release build.
- **[quick-send-design.md](quick-send-design.md)**: the frames and rules of Quick
  Send.
- **[quick-send-compression.md](quick-send-compression.md)**: sending files
  compressed.
- **[relay-design.md](relay-design.md)**: the Reach relay, its threat model, and
  the limits as built.
- **[shared-input-threat-model.md](shared-input-threat-model.md)**: the threats of
  one device typing on another.
- **[vnc-design.md](vnc-design.md)**: Remote view over VNC.
- **[ci-image-switch.md](ci-image-switch.md)**: moving CI jobs to a prebuilt image.
  Not applied.
- **[restructure-plan.md](restructure-plan.md)**: the plan that gave the crates
  their folders.
- **[status-2026-12-23.md](status-2026-12-23.md)**: the state of the project on 23
  December 2026.
- **[qa/](qa/README.md)**: test plans, go/no-go sheets, the feature labels and the
  regression list.
- **[evidence/](evidence/README.md)**: logs and screenshots kept from real runs.
- **[images/](images/README.md)**: the screenshots in the README.
