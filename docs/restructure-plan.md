# Plan: structure and tests for the next features

A plan record, partly done. It was written so that the features in
`docs/roadmap.md` (Second Screen, Shared Keyboard and Mouse, Shared Clipboard,
Quick Send, Camera Link, Pick Up, Sound Only, Notice Sync, Remote View) can be
added without every one of them touching the same few files.

## Done (PR #63, merged)

- Crates moved into folders by layer: `core/ net/ media/ protocols/ ui/ apps/`.
- The three big files split by concern: sender `casting/` and `app/`, receiver
  `net/` and `window/`.
- `docs/features-map.md` (where each planned feature goes) and `scripts/check`
  (what CI runs, in CI's order). See `docs/features-map.md` for the current
  layout; the layout section below is the original target, kept for the record.

Current line and test counts are not kept here, because they go stale; run
`cargo test --all` and `wc -l` for the real numbers.

## Still planned, none of it started

- The test gaps (see Tests below), with the gate and signaling first.
- `openplay-link`: pairing and per-ability permission.
- `openplay-platform`: one trait per OS service, with a Linux module and fakes.
- The message envelope, with a `PROTOCOL_VERSION` bump.
- The abilities themselves, one at a time, in the order in `docs/roadmap.md`.

## Why (the original problems)

1. **Three huge files did too much.** `casting.rs` held OpenPlay, AirPlay and
   Miracast sending plus capture and statistics; `net.rs` held discovery, the
   server, the Allow gate and the session loop. (Split: done.)
2. **No place for an ability that is not a cast.** There is one wire message
   type (`SignalingMessage`) for the cast session only. Typing, clipboard and files
   need their own permission and their own messages. (Open.)
3. **Platform code is scattered** as `#[cfg(target_os = ...)]` in many files.
   Input injection, clipboard and notifications differ on every system. (Open.)
4. **Thirteen crates in one flat folder.** (Done.)
5. **Gaps in tests**, listed below. (Open.)

## Target folder layout

A single repo and single workspace stay. Crates move into folders by layer.
`CLAUDE.md` says paths are defined once in the root `Cargo.toml`, so a move
changes that file, the CI and packaging paths, and the docs, not every crate.

```
crates/
  core/        openplay-common  openplay-protocol  openplay-crypto
  net/         openplay-signaling  openplay-discovery
  media/       openplay-capture  openplay-pipeline
  protocols/   openplay-airplay  openplay-miracast
  link/        openplay-link        NEW: pairing and per-ability permission
  platform/    openplay-platform    NEW: one trait per OS service (see below)
  abilities/   openplay-second-screen  openplay-shared-input  openplay-clipboard
               openplay-quick-send  openplay-camera-link  openplay-pick-up
               openplay-sound-only  openplay-notice-sync  openplay-remote-view
               (none exists yet: a folder is made here only with its crate, when
               the ability is built; the list lives in docs/roadmap.md)
  apps/        openplay-app  openplay-sender  openplay-receiver
  ui/          openplay-ui
android/       later, made with the app: Android and its Java/Kotlin capture source
```

### The new pieces

- **`openplay-link`**: one place that owns "which devices are paired" and "which
  abilities each device may use". An `Ability` is an enum (`Cast`, `Audio`,
  `SecondScreen`, `Input`, `Clipboard`, `Files`, ...). Allowing `Cast` never
  grants another. Each ability has its own Allow and code step, and one switch to
  stop it. The existing pairing code (`openplay-crypto/pairing.rs`) is reused, not
  rewritten.
- **A message envelope**: the wire format gets a top level of `Session` (what
  exists today) and `Ability { kind, payload }`. This is an incompatible change,
  so `PROTOCOL_VERSION` goes from 2 to 3.
- **`openplay-platform`**: traits such as `InputInjector`, `InputCapturer`,
  `Clipboard`, `Notifier`, `VirtualDisplay`, with a `linux/`, `macos/` and
  `windows/` module each and a fake for tests. Abilities talk to the trait, so the
  `cfg` lines live in one crate. Linux: portals `RemoteDesktop`, `InputCapture`
  and `ScreenCast` (all three exist on GNOME 50, checked on this machine).
- **Superseded (13 Dec 2026):** one `openplay-abilities` crate with a module per
  ability instead of a crate each; only Camera Link gets its own crate (video
  devices). See `docs/features-map.md`. Original text: each ability is its own crate, built on `openplay-link` and
  `openplay-platform`, and the apps only choose which to turn on.

### Splitting the big files (no behaviour change)

- `sender/src/casting.rs` became `casting/{mod, airplay, miracast, capture}.rs` plus `casting/openplay/{mod, connect, handshake, identity, session}.rs` (done).
- `receiver/src/net.rs` became `net/{mod, gate, session, tests}.rs` (done).
  `mod.rs` keeps startup and advertisement; split it further only if it grows.
  The Allow gate gets its own file so every change to it is easy to see in review.
- `sender/src/app.rs` became `app/{mod, list, options, casts, cast_view, add_dialog}.rs` (done).
- `receiver/src/window.rs` became `window/{mod, prompt, waiting, video}.rs` (done); the prompt and code page are in `prompt.rs`.

## Tests

Four tiers, each said out loud so nobody thinks a green run means more than it does.

1. **Unit** (count changes; run `cargo test --all`): pure logic, no network, no GStreamer devices.
2. **In-process loopback**: two real peers in one process (signaling loopback,
   WebRTC loopback). Used for every new ability with a fake `platform` underneath.
3. **Real desktop, on one machine** (`#[ignore]`, run by hand): the portals, a
   real browser, real capture. Each one is listed in `docs/testing.md` with the
   exact command and what it proves.
4. **Two real machines, by hand**: a checklist, since nothing automatic covers
   it. This tier has **never been done** for any protocol, and the plan keeps
   saying so.

Gaps to fill first, because a new ability multiplies them:

| Area | Missing |
|---|---|
| Allow gate (`net/gate.rs`) | A same-connection second request must not change the name on a prompt (the review found it can) |
| Signaling server | Silent connection limit, message-queue overflow, a peer that only answers pings |
| Pairing store | A corrupt file must not erase remembered devices; two writers |
| Sender | A failed `pipeline.stop()` must not hide a lost session; reconnect with Second Screen |
| `openplay-app`, `openplay-ui` | No tests at all; at least the page switching and the "someone wants to cast" banner |
| Pipeline | Thin for 2600 lines; each pipeline builds and ends cleanly with test sources |

Also add: a `scripts/check` that runs exactly what CI runs (fmt, clippy with
`-D warnings`, test, release build), so "it passes here" and "it passes in CI"
are the same sentence. CI already uses the newest stable Rust, which has broken
us once on a lint.

## Progress record (branch `refactor/folder-layout`, merged in #63)

- Done: crates moved into `core/ net/ media/ protocols/ ui/ apps/`.
- Done: `sender/src/casting.rs` split into `casting/{mod, airplay, miracast, openplay, capture}.rs`.
- Done: `receiver/src/net.rs` split into `net/{mod, gate, session, tests}.rs`.
- Dropped: README-only placeholder folders for planned abilities, `link/`,
  `platform/` and `android/`. Empty folders under `crates/` read as code that
  exists; each folder is now made together with its crate.
- Done: `sender/src/app.rs`, `casting/openplay.rs` and `receiver/src/window.rs` split (no behaviour change; test counts unchanged).
- Done: `docs/features-map.md` (where each planned feature goes) and `scripts/check`.
- Not yet (still open): the test gaps;
  `openplay-link`; `openplay-platform`; the message envelope.

## Order of work

Never mixed with PR #60 or #61, because moving files while those are open
makes every review conflict.

1. Merge #60 and #61.
2. **Move folders only.** No code change. `git mv` keeps history. Done when
   `cargo test --all` still passes, and CI, the `.deb` and the Flatpak
   paths all still work.
3. **Split the three big files.** No behaviour change. Same tests.
4. **Fill the test gaps above**, with the gate and signaling fixes first.
5. **`openplay-link` and the message envelope**, and bump `PROTOCOL_VERSION`.
6. **`openplay-platform`** with the Linux module and the fakes.
7. **Abilities one at a time**, in the order in `docs/roadmap.md`. Each ships
   with its own permission, its fake-based loopback test, and a line in
   `docs/testing.md` for what has and has not been tried.

## Risks

- A folder move touches CI, `build-deb.sh`, the Flatpak manifest and many
  doc paths. Check each one by building the `.deb` again.
- The new envelope breaks old versions on the wire. That is fine while there are
  no other users, and `PROTOCOL_VERSION` makes it fail loudly, not silently.
- Platform traits designed from Linux alone may not fit macOS and Windows. Keep
  them small, and say in the docs that only Linux has been tried.
- Typing on another computer is the most dangerous ability in the list. It
  gets its own review for the permission rules before anything is built.
