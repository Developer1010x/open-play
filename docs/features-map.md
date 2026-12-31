# Where each feature goes

A map for contributors: for each feature, where its code lives, what it must leave
alone, and what proves it. What is done and what is open is in
[roadmap.md](roadmap.md); what was tried on real devices is in the
[README](../README.md). *Built* here means the code is in 1.0.0 and tested in one
process. It does not mean that somebody has seen it work.

## Rules that every feature shares

- **Transport.** Every ability that is not video travels over a WebRTC data channel,
  labelled with the ability's name, on the peer connection that
  `crates/media/openplay-pipeline/src/webrtc.rs` builds. No second socket protocol.
- **Wire format.** Protocol 3 has two families, told apart by the `type` field:
  `Session`, and `Ability { kind, request | grant | deny | stop }`. See
  [protocols.md](protocols.md#abilities-and-data-channels).
- **Consent.** One question per ability per session, on the device it affects. A
  question is exclusive: while one is up, a second asker gets `busy`. Allowing a cast
  never grants anything else, and no timeout accepts. The rules are in
  `crates/abilities/openplay-abilities/src/grants.rs`.
- **Privacy.** No keystrokes, clipboard contents, notification text, links or file
  names in logs, at any level.
- **OS services.** One small trait per service, with a fake for tests, in
  `crates/abilities/openplay-abilities/src/platform/`. The table of which trait has a
  real implementation is at the top of its `mod.rs`.
- **Android.** A change to a message, a limit or a wording that both sides have is
  mirrored under `android/`, and the shared vectors in `fixtures/` are written by the
  Rust tests, never by hand.

## Test tiers

Every claim names the tier that proves it. The commands are in
[testing.md](testing.md).

| Tier | Where | Proves |
|---|---|---|
| 1. Unit | CI | Logic: grants, prompts, sanitising, message shapes |
| 2. In-process loopback | CI | Two real peers in one process with fake services: request, prompt, grant, data, stop |
| 3. Real desktop, one machine | By hand | The system's own dialogs and services |
| 4. Two real machines | By hand | The feature itself. Nothing is called working without this tier, with the logs of both ends |

No cast has a full tier 4 record yet. The nearest thing is Quick Send without a cast
(`docs/evidence/quick-send-files-only/`).

## Feature by feature

Names are written exactly so. In this table `S` is `crates/apps/openplay-sender/src`,
`R` is `crates/apps/openplay-receiver/src`, and `A` is
`crates/abilities/openplay-abilities/src`.

| Feature | Code | State |
|---|---|---|
| OpenPlay cast | `S/casting/openplay/`, `R/net/`, `openplay-signaling`, `openplay-pipeline` | Built; hand runs between two machines, none fully recorded |
| [Second Screen](#second-screen) | `openplay-capture`, `openplay-pipeline`, `S` | Linux with GNOME; Mac experimental; Windows not built |
| [Sound Only](#sound-only) | `openplay-pipeline`, `openplay-airplay/src/raop/`, `S/casting/` | Linux sender only; tier 2 |
| [Quick Send](#quick-send) | `A/quick_send/`, `S/casting/openplay/files.rs`, `R/net/files.rs` | Built; without a cast, sent by hand between two machines |
| Quick Send from other programs | `openplay-local-send`, `crates/apps/openplay-app/src/local_send.rs`, `tools/openplay-nekodrop-plugin` | Tier 2; no real helper program tried. See [local-send.md](local-send.md) |
| [Shared Clipboard](#shared-clipboard) | `A/clipboard.rs`, `A/clipboard/`, `S/casting/openplay/clipboard.rs`, `R/net/clipboard.rs` | Tier 2 |
| [Pick Up](#pick-up) | `A/link.rs`, `S/casting/openplay/link.rs`, `R/net/link.rs` | Tier 2 |
| [Touch control](#touch-control-and-shared-keyboard-and-mouse) | `A/input/`, `A/platform/`, `R/net/input.rs`, `android/core-input` | A tablet moved the pointer of one Mac |
| [Camera Link](#camera-link) | `A/camera_link/`, `R/net/camera.rs`, `android/core-camera` | Linux computer only; tried with one tablet |
| [Notice Sync](#notice-sync) | `A/notice_sync/`, `R/net/notices.rs`, `android/core-notices` | Emulator run; no real phone |
| [Remote view](#remote-view) | `openplay-vnc`, `crates/apps/openplay-app/src/remote_view.rs` | Tier 2, scripted server |
| [Reach](#reach-across-networks) | `tools/openplay-relay`, `openplay-reach`, `R/net/reach.rs`, `S/casting/openplay/reach.rs`, `android/core-reach` | Experimental; tier 2 |
| Receiving from Apple devices | `openplay-airplay-rx`, `R/airplay_rx.rs`, `R/uxplay.rs`, `android/core-airplay` | See [airplay-rust-receiver.md](airplay-rust-receiver.md) and [uxplay-wiring.md](uxplay-wiring.md) |
| Drawing and presenter control | `R/window/` (`layout.rs`, `annotate.rs`, `video.rs`), `android/core-drawing` | Tier 1; no real touch board. Local to the receiver, nothing on the wire |
| [Room mode](#room-mode) | `R/window/room.rs`, `openplay-common` | Tier 1 |
| [Status icon](#menu-bar--tray) | `crates/apps/openplay-app/src/tray*.rs` | Linux and macOS driven by script; Windows: icon clicked by hand on one computer, its menu never run |
| [Command line](#command-line) | `crates/apps/openplay-app/src/cli.rs` | Used for hand runs |
| [Play a file on a TV](#play-a-file-on-a-tv) | `openplay-dlna`, `S/app/media.rs` | Tier 2; no real TV |
| Live captions | `openplay-captions`, `R/captions*.rs`, `android/core-captions` | In no release build. See [live-captions-design.md](live-captions-design.md) |
| "Print Inbox" | `openplay-ipp` | A library; no app calls it. No real phone tried |
| Receiving over AirDrop | `openplay-airdrop` | A library; no app calls it. No Apple device tried |
| Present from a browser | none | A spike only: [browser-sender.md](browser-sender.md) |

### Second Screen

The other device becomes an extra monitor, not a mirror. OpenPlay receivers only.

- **Lives in:** `openplay-capture`: `portal.rs` (the ScreenCast portal's virtual monitor
  on GNOME), `virtual_display.rs` (the extra display of a Mac, through classes Apple does
  not document) and `display_stream.rs` (its pictures);
  `openplay-pipeline/src/display_source.rs` (those pictures as a pipeline source); the
  option in the sender and `openplay cast --second-screen`.
- **Must not touch:** input of any kind. Touch that goes back is touch control, behind
  its own question.
- **Tried:** from a Linux GNOME laptop, and from a Mac, to one Android tablet. Never to a
  desktop receiver, by any record.
- **Open:** Windows. It needs a display driver.

### Sound Only

Only the computer's sound, with no screen capture. Linux senders only:
`start_openplay_cast` refuses it on every other system.

- **To OpenPlay receivers:** `openplay-pipeline/src/sound_sender_pipeline.rs`. There is no
  wire change: the offer has an `m=audio` line and no `m=video` line, which the receiver
  reads (`offer_has_video` in `net/session.rs`) before it shows the sound card instead
  of a picture. Consent is the same as for a cast. The Allow prompt cannot say "Sound
  Only", because the request has no field for it.
- **To AirPlay speakers and TVs:** classic RAOP in `openplay-airplay/src/raop/`,
  `openplay-pipeline/src/airplay_audio_pipeline.rs`,
  `openplay-discovery/src/raop_lookup.rs` and
  `openplay-sender/src/casting/airplay_audio.rs`. See
  [protocols.md](protocols.md#audio-sound-only-raop).
- **Must not touch:** `fairplay.rs` (refuse a receiver that needs FairPlay) and
  `openplay-capture`.
- **Proven by:** tier 2: `audio_only_arrives_without_video` in
  `openplay-pipeline/tests/webrtc_loopback.rs`, and whole RAOP sessions against a fake
  receiver in `raop/tests.rs`. Tier 4 is not done for either.
- **Open:** Windows, a Mac and Android as senders; retransmit requests, passwords and
  pairing for AirPlay sound.

### Quick Send

Files and folders to an OpenPlay receiver, during a cast or without one
(`SessionRequest.files_only`).

- **Lives in:** `quick_send/` in `openplay-abilities` (frames, names, transfer, optional
  compression), `openplay-pipeline/src/quick_send_channel.rs` and
  `data_only_pipeline.rs`, and `files.rs` in both apps. Design:
  [quick-send-design.md](quick-send-design.md).
- **Must not do:** overwrite a file, open or run a received file, log a file name, or
  save anything before a person accepts.
- **Proven by:** tier 1 for names and limits; tier 2 `quick_send_loopback.rs` and
  `data_only_loopback.rs`; by hand between a Mac and a Linux laptop, both ways.
- **Open:** a recorded run during a cast, any run on Windows, and files without a cast to
  the Android app, which refuses such a request.

### Shared Clipboard

Text goes to the other device when a person presses the button. No automatic mode.

- **Must not do:** send anything by itself, send files (that is Quick Send), or log
  contents. **The mark of a password manager is not seen by the apps:** the buttons send
  what is copied and say so. What detection would need is in
  [protocols.md](protocols.md#abilities-and-data-channels).
- **Proven by:** tier 1 and 2 only.

### Pick Up

One web link to the other device during a cast.

- **Lives in:** `link.rs` in `openplay-abilities` (`validate_link`, `LinkPrompt`,
  `LinkPipe`) and `link.rs` in both apps. `SystemUrlOpener` hands the link to the OpenURI
  portal, `/usr/bin/open` or `ShellExecuteExW`. On Android: `android/core-links`.
- **Must not do:** take anything but `http` and `https`, or open a link before a person
  presses Open on that link. A grant never skips that question.
- **Proven by:** tier 1 and 2. No link was opened by a real browser yet.

### Touch control, and Shared Keyboard and Mouse

A phone that shares its screen moves the pointer of the computer it shares to. Shared
Keyboard and Mouse between two computers would use the same rules and is not built:
nothing reads a computer's own keyboard and mouse (`InputCapture` has only a fake).

- **Lives in:** `input/` in `openplay-abilities` (state machine, one controlling device,
  key and chord checks, release of every key on every exit, rate limits, watchdog), the
  injectors in `platform/`: the RemoteDesktop portal on Linux, `CGEventPost` on macOS,
  `SendInput` on Windows; and `net/input.rs` in the receiver. Threats:
  [shared-input-threat-model.md](shared-input-threat-model.md).
- **Must not do:** be granted by a cast, be granted "always", or log a key, a button or a
  movement.
- **Proven by:** tier 1 and 2 with the fake injector. By hand, a tablet's swipes moved
  the pointer of one Mac; a tap, a key, a drag and a scroll were not tried. Never run on
  Windows by a person.

### Camera Link

The phone's camera as a webcam of the computer. The computer side is Linux only.

- **Lives in:** `camera_link/` in `openplay-abilities`,
  `openplay-pipeline/src/camera_link_pipeline.rs`, `net/camera.rs` in the receiver, and
  `android/core-camera`. The camera is offered to the desktop through PipeWire; an
  existing v4l2loopback device is used only where that is missing.
- **Must not do:** take a frame before the grant, or log or keep one.
- **Proven by:** tier 1 and 2, an emulator run
  (`docs/evidence/android-phone-abilities/`), and one tablet by hand. The tier 3 test is
  `camera_link_pipeline.rs`, run with `--ignored`.

### Notice Sync

The phone's notifications on the computer.

- **Lives in:** `notice_sync/` in `openplay-abilities`, `net/notices.rs` in the receiver,
  `DesktopNotifications` in `platform/`, and `android/core-notices`.
- **Must not do:** write notification text to disk or to a log, or show anything while
  the "Show this phone's notices" switch is off.
- **Limit:** on macOS a notice that was shown cannot be taken down again.
- **Proven by:** tier 1 and 2 and an emulator run. No real phone, and never on Windows by
  a person.

### Remote view

Another computer's screen over VNC, in the PC app and with `openplay view`. View only:
`openplay-vnc` has no way to send a key or a mouse event.

- **Must not do:** gain control without the input rules above and a gate of its own.
- **Proven by:** `openplay-vnc/tests/scripted_server.rs`. Never a real VNC server. Design:
  [vnc-design.md](vnc-design.md).

### Reach (across networks)

The same OpenPlay session between two networks. How to use it is in
[reach.md](reach.md); the design is in [relay-design.md](relay-design.md).

- **Over a VPN** no code is involved but the address: the receiver shows its VPN address
  (`window/netaddr.rs`) and the sender labels a receiver "via VPN".
- **Through a relay:** `tools/openplay-relay` and `openplay-reach`. STUN is used here
  only, and only with a server the person typed (`WebRtcPeer::set_stun_server`). TURN is
  not built.
- **Must not touch:** the trust model. TLS, Allow and the code run inside the relay's
  pipe, so the relay cannot read or imitate. Casts on the local network use no STUN.
- **Proven by:** `tools/openplay-relay/tests/` and `scripts/android-reach-interop`, on one
  machine.

### Play a file on a TV

Send a video, music or picture file to a UPnP/DLNA MediaRenderer (most smart
TVs), which fetches and plays it itself. Not a cast: nothing is captured or
encoded, and the OpenPlay wire format is not involved.

- **Lives in:** `crates/protocols/openplay-dlna` (SSDP search, device
  description, AVTransport SOAP, a one-file HTTP server) and
  `crates/apps/openplay-sender/src/app/media.rs` (TV rows under the receiver
  list, a path box, Play/Pause/Stop). The hooks are one call each in
  `app/mod.rs` and `app/list.rs`. TVs are kept out of `DiscoveredReceiver` on
  purpose: they cannot be cast to, so every cast path would need a "not this
  one" arm.
- **Built today:** discovery every 30 s; `Stop`, `SetAVTransportURI` (with
  minimal DIDL-Lite), `Play`, then `GetTransportInfo` every 2 s until the TV
  reports it has stopped. The file server binds the interface facing the TV,
  answers only that TV's address, serves one 128-bit random path (`GET`/`HEAD`,
  single `Range`), and stops with the session. No file dialog exists in the
  workspace, so the file is chosen by typing its path or dropping it on the
  window.
- **Must not touch:** the cast consent flow and the OpenPlay protocol. Device
  XML and SSDP replies are untrusted: sizes and times are capped, every URL a
  device gives must be on the host that answered, and names are sanitised.
- **Proven by:** tier 1 for parsing, escaping and Range; tier 2 for a whole
  session against a scripted renderer on loopback
  (`crates/protocols/openplay-dlna/tests/fake_renderer.rs`). **Not yet played on
  a real TV.**

### Menu bar / tray

A status icon with a small menu, on Linux, macOS and Windows.

- **Lives in:** `crates/apps/openplay-app/src/`: `tray_model.rs` (the menu, free of any
  tray library), `tray.rs` (Linux, `ksni`, its own thread) and `tray_native.rs` (macOS and
  Windows, `tray-icon`, on the window's thread). On Windows the window is cloaked, not
  hidden, or the app would stop reading the icon (`hide_windows.rs`).
- **Must not touch:** consent. The menu never offers **Allow**; a request opens the
  window with the prompt. Closing the window hides it, and Quit really quits.
- **Proven by:** tier 1 for the menu; on Linux and on one Mac driven by a script. On
  one Windows 10 computer a click on the icon brought a closed window back; the
  menu was never run there.

### Do Not Disturb while casting

The sender pauses its own desktop notifications while any cast runs, and puts
them back as they were when the last one ends. Built; not tried on a real
desktop.

- **Lives in:** `crates/apps/openplay-sender/src/dnd.rs`, hooked from
  `app/casts.rs` (`poll_status`, every frame) and shown in `app/options.rs`.
  The key is `do_not_disturb_while_casting` in `AppConfig`, on by default.
- **How:** KDE Plasma: `Inhibit` on `org.freedesktop.Notifications` (a Plasma
  extension), held with the D-Bus connection. GNOME: `gsettings`
  `org.gnome.desktop.notifications show-banners`, old value read first and
  written back. Other desktops, macOS and Windows: nothing, logged once. The
  guard restores on drop, so closing the window mid-cast restores too; a
  killed process restores on KDE (connection closes) but not on GNOME.
- **Must not touch:** notification contents, which are never read or logged.
- **Proven by:** tier 1 with a fake backend (first cast pauses, later ones do
  nothing, last stop and drop restore, GNOME's previous value is kept); tier 3
  on GNOME and KDE is still to do.

### Room mode

A receiver on a smart board or meeting-room screen. First slice built; **not
tested on a real board**.

- **Lives in:** `crates/apps/openplay-receiver/src/window/room.rs` (PIN lock,
  lockout after wrong PINs, idle dimming), hooks in `window/mod.rs` and
  `window/waiting.rs`, `with_room_mode` called from `src/app.rs` only (the PC
  app does not lock). `room_mode`, `room_admin_pin` and the system overlay
  (`AppConfig::with_system_overlay`, `system_receiver_config_path`) in
  `crates/core/openplay-common/src/config.rs`. Autostart entry in
  `data/autostart/`, shipped as an example in the .deb.
- **Must not touch:** consent. Room mode locks the window only; it never
  accepts a sender, and the Allow prompt and the code are unchanged. Without a
  PIN, room mode refuses to start rather than lock everyone out.
- **Proven by:** tier 1 (`config_test.rs`, `window/room.rs` tests) for the
  overlay precedence, validation, PIN check, lockout and dimming; tier 3 on a
  real board (fullscreen kept, close refused, dim and wake by touch) not done.

### Command line

`openplay list` and `openplay cast --to <name|address>` on the PC app's
binary, for scripts and hotkeys. Tried by hand: `list` on a real network, and a cast
from one Mac to one Android tablet (`CHANGELOG.md`).

- **Touches today:** `crates/apps/openplay-app/src/cli.rs` (parsing, finding
  the receiver, the code prompt, Ctrl-C) and `main.rs`; the `pub use` lines
  in `crates/apps/openplay-sender/src/lib.rs` that export the casting
  functions, `CastControl` and the receiver types.
- **Must not touch:** casting logic. The command line calls the same
  `start_*_cast` functions and `CastControl` as the window. The security rules
  hold unchanged: a discovered OpenPlay receiver is pinned to its published
  fingerprint and refused without one; one given by address is unpinned and
  relies on the 6-digit code, the same as "Not listed?"; Allow is still
  pressed on the receiver.
- **Not yet:** `openplay stop` (needs a way to reach a running instance),
  Wi-Fi Direct Miracast (the command line browses mDNS only), and most of
  the window's quality, crop and sound options. `openplay cast --help` lists what
  there is.
- **Proven by:** tier 1 for argument parsing, name and address matching,
  pinning and the code's shape (`cargo test -p openplay-app`); tier 4 for a
  cast.

### Adaptive bitrate (OpenPlay casts)

The receiver watches what the network does to the video and asks the sender to
encode at a different bitrate, with the existing `BitrateHint` message. No
wire-format change and no `PROTOCOL_VERSION` bump.

- **Lives in:** `crates/media/openplay-pipeline/src/bitrate.rs`
  (`BitrateController`, pure and unit-tested; its rules are in the module
  docs), `ReceiverPipeline::network_sample` (reads `webrtcbin`'s video
  `inbound-rtp` stats), `set_encoder_bitrate` in `src/encoder.rs` and
  `SenderPipeline::set_bitrate`. The receiver's 2-second tick in
  `crates/apps/openplay-receiver/src/net/session.rs` samples and sends hints;
  `drive_session` in `crates/apps/openplay-sender/src/casting/openplay/session.rs`
  applies them.
- **Must not touch:** the consent and code gates. Hints are only sent for an
  admitted, connected session and only handled after admission.
- **Proven by:** tier 1 for the controller; tier 2 for the stats being read
  (`webrtc_loopback.rs`) and for a running `x264enc` / `vtenc_h264` lowering
  its output when told (`tests/bitrate_live.rs`). The VA, NVENC and Media
  Foundation encoders are checked against their docs only. Tier 4 on a lossy
  Wi-Fi link has not been done.

## How to add an ability

1. Add the `Ability` variant in `openplay-abilities/src/ability.rs` with its wire name
   and prompt text. A grant is for one session; "always" is only for low-risk abilities,
   never for input or control.
2. Add its module in `openplay-abilities`: the rules, and the frames of its data channel
   with a limit on every size and count. It gets a crate of its own only if it brings a
   heavy dependency.
3. If it needs an OS service, add one small trait in `platform/` with its fake in the
   same change. No stubs for other systems.
4. Wire the question and the stop switch in both apps: `net/` in the receiver,
   `casting/openplay/` in the sender. Decide what it does in
   room mode, through a relay and in a files-only session.
5. Tests: tier 1 for the logic and the input checks; tier 2 with the fake service for
   request, prompt, grant, data, stop and a second asker; and one that its content never
   reaches a log.
6. A frozen message format is not changed: an incompatible change is a new ability name
   (see [architecture.md](architecture.md#ability-data-channels-input-camera-notices)).
7. Write down which tier 3 and 4 runs were done, and on what. Until tier 4 is done, the
   documents say "built".
8. Run `scripts/check <crate>` for each crate you changed, then `scripts/check`.

## How to change one module without breaking the rest

**Keep the direction of dependencies.** These are the internal dependencies in each
crate's `Cargo.toml`, with `openplay-` left out in the last three columns:

| Crate | Uses | Used only by its tests | Used by (directly) |
|---|---|---|---|
| `openplay-common` | none | none | `-local-send`, `-capture`, `-airplay`, `-ui`, `-sender`, `-receiver`, `-app` |
| `openplay-protocol` | none | `-common` | `-signaling`, `-captions`, `-abilities`, `-airplay-rx`, `-airdrop`, `-sender`, `-receiver` |
| `openplay-crypto` | none | none | `-local-send`, `-abilities`, `-sender`, `-receiver`, `-app` |
| `openplay-crypto-jni` | none | `-crypto` | none |
| `openplay-signaling` | `-protocol` | `-crypto` | `-sender`, `-receiver` |
| `openplay-discovery` | none | none | `-sender`, `-receiver`, `-app` |
| `openplay-reach` | none | `-protocol`, `-crypto`, `-signaling` | `-sender`, `-receiver`, `-relay` |
| `openplay-local-send` | `-common`, `-crypto`, `-abilities` | none | `-app`, `-nekodrop-plugin` |
| `openplay-capture` | `-common` (Linux only) | none | `-pipeline`, `-sender`, `-app` |
| `openplay-pipeline` | `-capture` (macOS only), `-abilities` | `-protocol`, `-crypto`, `-signaling` | `-sender`, `-receiver`, `-app` |
| `openplay-captions` | `-protocol` | none | `-receiver` |
| `openplay-abilities` | `-protocol`, `-crypto` | none | `-local-send`, `-pipeline`, `-airdrop`, `-ipp`, `-sender`, `-receiver`, `-nekodrop-plugin` |
| `openplay-airplay` | `-common` | none | `-sender` |
| `openplay-airplay-rx` | `-protocol` | `uxplay-ref` | `-airplay-rx-jni`, `-receiver` |
| `openplay-airplay-rx-jni` | `-airplay-rx` | none | none |
| `openplay-miracast` | none | none | `-sender` |
| `openplay-dlna` | none | none | `-sender` |
| `openplay-vnc` | none | none | `-app` |
| `openplay-airdrop` | `-protocol`, `-abilities` | `-crypto` | none |
| `openplay-ipp` | `-abilities` | none | none |
| `openplay-ui` | `-common` | none | `-sender`, `-receiver`, `-app` |
| `openplay-sender` | `-common`, `-protocol`, `-crypto`, `-signaling`, `-discovery`, `-reach`, `-capture`, `-pipeline`, `-abilities`, `-airplay`, `-miracast`, `-dlna`, `-ui` | `-relay` | `-app` |
| `openplay-receiver` | `-common`, `-protocol`, `-crypto`, `-signaling`, `-discovery`, `-reach`, `-pipeline`, `-captions` (feature `captions`), `-abilities`, `-airplay-rx`, `-ui` | `-relay` | `-app` |
| `openplay-app` | `-common`, `-crypto`, `-discovery`, `-local-send`, `-capture`, `-pipeline`, `-vnc`, `-ui`, `-sender`, `-receiver` | none | none |
| `openplay-nekodrop-plugin` | `-local-send`, `-abilities` | none | none |
| `openplay-relay` | `-reach` | `-protocol`, `-crypto`, `-signaling` | none |
| `uxplay-ref` | none | none | none |

Re-derive it with
`cargo tree -i <crate> --workspace -e normal,build,dev --prefix none` (add
`--target all` to include other systems' dependencies) whenever a manifest
changes; `scripts/check <crate>` reads the same edges from the manifests.

Rules that keep this working:

- Library crates never depend on an app crate. Only `crates/apps/` sits on top.
- No ability depends on `crates/protocols/`, and `openplay-abilities` depends only on
  `-crypto` and `-protocol`.
- A manifest lists what is actually used. Drop a call path, drop the
  dependency.

**Test what you changed and what sits above it.** `scripts/check <crate>` runs
fmt, clippy (`-D warnings`) and tests for that crate plus every crate that
depends on it. So a change in `openplay-ui` runs the three app
crates, and a change in `openplay-protocol` runs most of the workspace. Before
pushing, run `scripts/check` with no argument: it runs CI's main steps.

What each CI job covers is in [contributing.md](contributing.md#ci-jobs).
A new library crate is covered by the cross-platform and MSRV jobs
automatically. Add it to their `--exclude` lists only if it needs GStreamer or
PipeWire, and say why in the workflow comment.
