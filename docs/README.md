# OpenPlay documentation

## What it is

- **[REQUIREMENTS.md](REQUIREMENTS.md)** — purpose, users and requirements with
  their implementation status
- **[DESIGN.md](DESIGN.md)** — short design overview and the main trade-offs
- **[standards.md](standards.md)** — standards
- **[roadmap.md](roadmap.md)** — roadmap

## Using it

- **[install.md](install.md)** — prerequisites, building, running, and what
  works on which platform
- **[configuration.md](configuration.md)** — every `config.toml` key, its valid
  range, CLI overrides, and logging
- **[troubleshooting.md](troubleshooting.md)** — capture, encoder, discovery and
  per-protocol failures, starting with the symptoms that are unimplemented
  features rather than bugs
- **[two-machine-test.md](two-machine-test.md)** — how to run one OpenPlay cast
  between two Linux machines and report it (issue #55), with
  `scripts/two-machine-test` for the environment and log summary

## Working on it

- **[architecture.md](architecture.md)** — crate graph, how the three casting
  paths fit together, and the conventions that are easy to break by accident
- **[protocols.md](protocols.md)** — Miracast RTSP M1–M7, the AirPlay handshake,
  and the OpenPlay/WebRTC message set and state machines
- **[crypto.md](crypto.md)** — what is fixed, what is not, and why the tests are
  shaped the way they are. Read this before touching `openplay-airplay`
- **[../AGENTS.md](../AGENTS.md)** — the workflow rules for people and AI tools, and
  the grounding rules; points to `CLAUDE.md` for code quality
- **[releasing.md](releasing.md)** — how a version gets out; **[qa/](qa/v0.2.0-go-no-go.md)** — the go/no-go sheet and the beta's feature labels (drafts).
- **[formats/README.md](formats/README.md)** — plan, test-report, go/no-go and PR shapes;
  **[../.claude/agents/README.md](../.claude/agents/README.md)** — the agent set
- **[contributing.md](contributing.md)** — the commands CI runs, platform
  gating, and how to test crypto without fooling yourself
- **[packaging.md](packaging.md)** — what lives in `data/` and `flatpak/`, and
  the D-Bus setup Wi-Fi Direct needs

- **[testing.md](testing.md)** — the four test tiers, the commands, and what has never been tried

## Planned work

- **[features-map.md](features-map.md)** — where each planned feature goes, what it must not touch, and how to change one crate without breaking the rest
- **[reach.md](reach.md)** — casting across networks: over a VPN (the receiver shows its VPN address), or through a relay you run (EXPERIMENTAL)

"Sound Only" casting to OpenPlay receivers is built and tested in-process on one machine (Linux sender), never tried between two machines; to AirPlay it is built and not tried on real hardware. "Second Screen" (extend the
desktop) has capture and a sender option on Linux (GNOME) and has never been
tried with a real cast. See [roadmap.md](roadmap.md).

- **[live-captions-design.md](live-captions-design.md)** — design for opt-in, on-device live captions of a cast's sound (issue #117). Design only, no code
- **[airplay-receiver-design.md](airplay-receiver-design.md)** — design for
  receiving AirPlay on Linux (iPhone or Mac casting *to* this machine). Design
  only, no code. Kept for its protocol value: the FairPlay decision has been
  made and it rules the useful half of this out
- **[relay-design.md](relay-design.md)** — design and threat model for the Reach relay (R2, card #99): a rendezvous server that forwards bytes it cannot read, and what was built. EXPERIMENTAL, never tried between two networks
- **[vnc-design.md](vnc-design.md)** — design for viewing a VNC screen (and what
  "a VNC server in the receiver" would and would not mean). Slices 0 and 1, the
  `openplay-vnc` client core, are built and tested in-process only; the rest is design
- **[android-receiver-design.md](android-receiver-design.md)** — design for an Android app that both receives (all devices, with a touch UI and touch sent back) and sends (phones and tablets only; boards are a receive-only build). Design only, no Android code exists

## Start here

Depending on what you are doing:

| If you want to… | Read |
|---|---|
| Cast something | [install.md](install.md) |
| Test a cast between two machines | [two-machine-test.md](two-machine-test.md) |
| Work out why it will not cast | [troubleshooting.md](troubleshooting.md) |
| Understand the codebase | [architecture.md](architecture.md) |
| Implement a protocol feature | [protocols.md](protocols.md) |
| Touch anything cryptographic | [crypto.md](crypto.md) |
| Package it, or fix Wi-Fi Direct permissions | [packaging.md](packaging.md) |
| Receive AirPlay on Linux | [airplay-receiver-design.md](airplay-receiver-design.md) |
| Send a pull request | [contributing.md](contributing.md) |

The [README](../README.md) Status section is the authority on what currently
works, and its Security model section is worth reading before you point a
receiver at an untrusted network.

Read every "works" here carefully. All three casting paths are now connected to
the binaries, so the interesting distinction is no longer *wired* versus
*unwired* but **wired versus verified** — and none of them has a confirmed
success against the hardware or second machine it aims at. Where a claim rests
only on an in-process test, these documents say so.
