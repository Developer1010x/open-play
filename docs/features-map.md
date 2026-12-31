# Where each feature goes

A map for contributors: for each planned feature, which code it touches today,
where its new code will live, what it must leave alone, and which test tier is
allowed to call it working. None of these features is finished. The plan behind
this file is the team's plan book (sections 4, 5, 9 and 14) and
[restructure-plan.md](restructure-plan.md); the user-facing list is
[roadmap.md](roadmap.md).

Paths marked *planned* do not exist yet. A folder or crate is created only in
the same change as its first real code, never as an empty placeholder.

## The planned pieces

| Planned crate | Path | What it owns |
|---|---|---|
| `openplay-link` | folded into `openplay-abilities` (#83) | Which devices are paired and which abilities each may use: the `Ability` enum and grants of (device, ability, until when). Reuses `PairedStore` and `auth_proof` from `crates/core/openplay-crypto/src/pairing.rs` rather than rewriting them |
| `openplay-platform` | folded into `openplay-abilities` as its `platform` module (#83) | One small trait per OS service (`InputCapture`, `InputInjector`, `Clipboard`, `Notifier`, `VirtualDisplay`, `UrlOpener`), each with a Linux implementation and a test fake. All `#[cfg(target_os)]` for these services lives here. A trait exists only once it has two implementations (Linux plus the fake) |
| `openplay-abilities` | `crates/abilities/openplay-abilities` (**built, no caller yet**) | The `Ability` enum, grants of (paired device id, ability, scope) with "always" only for Link and Files, and the exclusive ability consent prompt (`Busy` for a second asker, names checked with `openplay_protocol::check_name`), reusing `PairedStore`. Its `platform` module holds the OS service traits (`UrlOpener`, `Clipboard`, `Notifier`, `InputInjector`, `InputCapture`, `VirtualDisplay`), each with a fake; only `UrlOpener` has a real one (Linux, OpenURI portal). Tier 1/2 tests only. One module per ability will be added here; an ability moves to its own crate only when it brings a heavy dependency the others should not pay for |
| `openplay-camera-link` | `crates/abilities/openplay-camera-link` (*planned*) | The one ability with its own crate, because of video-device dependencies |
| `openplay-relay` | `tools/openplay-relay` | Reach rendezvous server: a separate binary with no database |

Shared rules that every row below depends on:

- **Transport.** Every ability that is not video travels over a WebRTC data
  channel, labelled by ability, on the peer connection that
  `crates/media/openplay-pipeline/src/webrtc.rs` already builds. No second
  socket protocol.
- **Wire format.** Protocol v3 (built, #93) has two families: `Session` (the
  messages from before, unchanged on the wire) and
  `Ability { kind, request | grant | deny | stop }`, told apart by the `type`
  field. `PROTOCOL_VERSION` in `crates/core/openplay-common/src/lib.rs` is 3.
  See [protocols.md](protocols.md#abilities-and-data-channels).
- **Consent.** One prompt per ability per session, on the device it affects,
  with the same exclusive rule as the cast prompt in
  `crates/apps/openplay-receiver/src/net/gate.rs`: one prompt at a time, a
  second asker gets `Busy`. Allowing a cast never grants anything else.
- **Privacy.** No keystrokes, clipboard contents, notification text or file
  names in logs, at any level.

These apply to the planned rows: the Shared Keyboard and Mouse, Clipboard,
Quick Send, Pick Up, Notice Sync, Camera Link and Remote View rows all assume
`openplay-link`, the data channel and the v3 envelope exist. Build those first.

## Test tiers

From [restructure-plan.md](restructure-plan.md#tests). Every claim names the
tier that proves it.

| Tier | Where | Proves |
|---|---|---|
| 1. Unit | CI | Logic: grants, prompts, sanitising, message shapes |
| 2. In-process loopback | CI | Two real peers in one process, fake platform underneath: request, prompt, grant, data, stop. Today's examples: `crates/net/openplay-signaling/tests/loopback.rs`, `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` |
| 3. Real desktop, one machine | By hand, `#[ignore]` | The portals actually prompt and deliver |
| 4. Two real machines | By hand, checklist | The feature itself. Nothing is called working without this tier, with a log |

Tiers 1 and 2 are what `cargo test --all` and `scripts/check` run. Tiers 3 and 4
are not run by CI, and no tier-4 run has been recorded for any feature yet.

## Feature by feature

The comparison column is there only so the team can say what each feature is
like. Those names are trademarks and do not belong in the app, the docs
elsewhere, or the store pages.

| Feature | Comparison only: closest Apple feature | Lives in | Proven by |
|---|---|---|---|
| Second Screen | Sidecar | existing capture, sender and receiver crates; grant in `openplay-link` | tier 4 |
| Shared Keyboard and Mouse | Universal Control | `openplay-abilities` (input module) + `openplay-platform` | tier 1 pure logic built (no portal, no transport, never run on a real desktop); tier 3, then 4 not done |
| Shared Clipboard | Universal Clipboard | `openplay-abilities` (clipboard module) + `openplay-platform` | tier 3, then 4 |
| Quick Send | AirDrop | `openplay-abilities` (files module) | tier 2, then 4 |
| Camera Link | Continuity Camera | `openplay-camera-link` | tier 3, then 4 |
| Pick Up | Handoff | `openplay-abilities` (link module) + `openplay-platform` | tier 2, then 4 |
| Sound Only | AirPlay audio | to AirPlay: `openplay-airplay/src/raop/` + pipeline + sender (built); to OpenPlay: `SoundSenderPipeline`, sender and receiver crates (built, never tried between two machines) | tier 2 (fake receiver; in-process loopback); tier 4 not done |
| Notice Sync | iPhone notifications | `openplay-abilities` (notices module) + `openplay-platform` | tier 2, then 4 |
| Remote View | Screen Sharing | `openplay-abilities` (remote view module), reusing input | tier 4b |
| Reach | (none) | `tools/openplay-relay`, `crates/net/openplay-reach` | tier 4b |
| Menu bar / tray | (none) | the app crates and `openplay-ui` | tier 3 on each OS |
| Board: presenter control and drawing | (none) | `crates/apps/openplay-receiver/src/window/` (`layout.rs`, `annotate.rs`, `video.rs`); receiver-local, no protocol change | tier 1 (layout, strokes) done; tier 3 on a real touch board not done |
| Present from a browser | (none) | `openplay-signaling` (page on the same port), receiver, a wasm build of `pairing.rs`; design and spike in [browser-sender.md](browser-sender.md) | tier 3 per browser, then 4 |
| Room mode | (none) | `crates/apps/openplay-receiver/src/window/room.rs`; `openplay-common` config | tier 1 for the logic, then tier 3 on a board |
| Command line | (none) | `crates/apps/openplay-app/src/cli.rs` | tier 1, then 4 |
| Play a file on a TV | (none) | `crates/protocols/openplay-dlna` + `crates/apps/openplay-sender/src/app/media.rs` | tier 2, then a real TV |
| Print Inbox | AirPrint | `crates/protocols/openplay-ipp` (a library; no app calls it yet) | tier 2 done (`tests/loopback.rs`); a real phone not tried |

### Second Screen

Use another device as an extra monitor, not a mirror. The capture side exists
for a Linux sender (GNOME) and, EXPERIMENTAL, for a Mac (private Apple
classes; cast from one Mac to one Android tablet on 31 December 2026, see the
README's Status table). Not for a Windows sender.

- **Touches today:** `crates/media/openplay-capture/src/portal.rs` and
  `src/desktop.rs` (`start_second_screen`, the ScreenCast portal's virtual
  monitor); `src/virtual_display.rs` (the extra display on macOS) and
  `src/display_stream.rs` (its pictures);
  `crates/media/openplay-pipeline/src/display_source.rs` (those pictures as a
  pipeline source); `crates/apps/openplay-sender` (the Second Screen option);
  `crates/apps/openplay-receiver` (full-screen, unscaled display, and reporting
  its resolution back so the virtual monitor matches it);
  `crates/core/openplay-protocol` if the resolution report needs a message.
- **Will live in:** the existing crates above. The `SecondScreen` grant goes in
  `openplay-link`. The virtual monitor moves behind `VirtualDisplay` in
  `openplay-platform` only when that trait has its fake.
- **Must not touch:** input of any kind. Touch on the receiver going back as
  input belongs to Shared Keyboard and Mouse, behind its own grant.
  `crates/protocols/` (the other casting protocols) is out of scope.
- **Proven by:** tier 3 for the portal producing a virtual monitor; tier 4
  (two Linux machines, a window dragged across and back) for the feature.
  Linux GNOME only; Windows and macOS are cut for 2027.

### Shared Keyboard and Mouse

One mouse and keyboard across two computers. The most dangerous ability in
the list.

- **Status (EXPERIMENTAL, off by default, GNOME, v0.3.0-beta):** pure logic
  built and unit-tested in `crates/abilities/openplay-abilities/src/input/`
  (state machine, exclusive slot, key and chord checks, release-all on every
  exit, rate limits, watchdog, take-back, indicator text, sender-side switch),
  with the fake injector only. **No portal, no transport, no UI, never run on a
  real desktop.** It does not work yet. Threat table and what is deferred:
  [shared-input-threat-model.md](shared-input-threat-model.md).

- **Touches today:** `crates/media/openplay-pipeline/src/webrtc.rs` (data
  channels, once added for the Foundation); `crates/core/openplay-protocol`
  (v3 `Ability` messages); the receiver's prompt in
  `crates/apps/openplay-receiver` and the sender's switch in
  `crates/apps/openplay-sender`.
- **Will live in:** an input module in `openplay-abilities`; `InputCapture`
  (InputCapture portal) and `InputInjector` (RemoteDesktop portal) in
  `openplay-platform`; the `Input` grant in `openplay-link`, per session only,
  never "always".
- **Must not touch:** the cast consent in
  `crates/apps/openplay-receiver/src/net/gate.rs` beyond calling through
  `openplay-link`; allowing a cast must never grant input. No logging of key
  or button events at any level. No X11 code.
- **Proven by:** tier 1 for "no key reaches the logs" (a CI test with a marker
  string) and for "release all keys on disconnect"; tier 2 with the fake
  injector; tier 3 for the portals; tier 4 on two GNOME machines, including
  pulling the network cable with a key held.

### Shared Clipboard

Copy on one device, paste on the other. Text first.

- **Touches today:** `crates/media/openplay-pipeline/src/webrtc.rs` (data
  channel); `crates/core/openplay-protocol` (v3 envelope); a switch in each app
  crate.
- **Will live in:** a clipboard module in `openplay-abilities`; the `Clipboard`
  trait in `openplay-platform`; the `Clipboard` grant in `openplay-link`.
- **Must not touch:** files (that is Quick Send). It must not send anything
  while its switch is off, must not send entries marked by a password manager,
  and must not log contents. No GNOME Shell extension. **This build does not
  detect the password-manager mark:** the apps read the clipboard through
  egui's paste, which gives text only, so a marked copy is sent when "Send
  clipboard" is pressed (the button says so). The rule exists and is tested in
  `openplay-abilities`; what detection would need is in `docs/protocols.md`.
- **Proven by:** tier 1 for the password-manager rule; tier 2 with a fake
  clipboard; tier 3 per desktop (automatic sync where the compositor allows a
  background clipboard reader, on demand on GNOME); tier 4 between two
  machines.

### Quick Send

Send files or a folder to a nearby paired device.

- **Touches today:** `crates/media/openplay-pipeline/src/webrtc.rs` (a
  reliable data channel); `crates/core/openplay-protocol`; a prompt and a
  progress view in each app crate.
- **Will live in:** a files module in `openplay-abilities`; the `Files` grant
  in `openplay-link`.
- **Must not touch:** `openplay-platform` should not be needed. A downloads
  directory helper belongs beside `config_dir` and `data_dir` in
  `crates/core/openplay-common/src/paths.rs` (there is none yet). Never overwrite an existing file, never open or run a
  received file, never log file names.
- **Proven by:** tier 1 for file-name sanitising (`..`, absolute paths, control
  characters); tier 2 for a transfer with checksums and cancel on both sides;
  tier 4 for a large folder between two machines.

### Camera Link

A phone's camera as the computer's webcam. Needs the Android app, which does
not exist in this repository yet.

- **Touches today:** the WebRTC receive path in
  `crates/media/openplay-pipeline/src/receiver_pipeline.rs` and
  `src/webrtc.rs`; the receiver side in `crates/apps/openplay-receiver`.
- **Will live in:** its own crate, `crates/abilities/openplay-camera-link`
  (*planned*), because a virtual camera (`v4l2loopback` first) is a dependency
  the other abilities should not carry. The `Camera` grant in `openplay-link`.
- **Must not touch:** `openplay-abilities` must not depend on it. The other
  apps' casting paths stay unchanged.
- **Proven by:** tier 3 for the virtual camera showing a test pattern in a
  video-call app; tier 4 with a real phone.

### Pick Up

Open the same link on the other device. The smallest ability, built first
because it exercises the whole Foundation.

- **Built (tier 1/2, in process):** the `link` module in `openplay-abilities`:
  `validate_link` (http/https only, a host, no user name, no hidden or
  direction-changing characters, 2048 characters at most; the normalised host
  is shown in full, `xn--` names are flagged) and `LinkPrompt` (one link at a
  time, `Busy` for a second, a grant never skips the prompt, no timeout,
  nothing opens until a person answers). `LinkPipe` is one end of the `link`
  data channel, and both desktop apps use it during a cast (`net/link.rs`,
  `casting/openplay/link.rs`). `SystemUrlOpener` hands the link to the OpenURI
  portal, `/usr/bin/open` or `ShellExecuteExW`. No opener has been tried on a
  real desktop, and nothing has run between two devices.
  The Android app has the same check, prompt and channel in Kotlin: it gets
  links while receiving a cast, and the phone build sends them, also while it
  shares its screen. Sending has run in unit tests only.
- **Touches today:** `crates/media/openplay-pipeline/src/webrtc.rs` (data
  channel); `crates/core/openplay-protocol`; a prompt in each app crate.
- **Will live in:** a link module in `openplay-abilities`; `UrlOpener`
  (OpenURI portal) in `openplay-platform`; the `Link` grant in `openplay-link`.
- **Must not touch:** anything but `http` and `https` URLs. It always asks
  before opening and shows the full domain.
- **Proven by:** tier 1 for the scheme check; tier 2 for request, prompt,
  grant, URL delivered to the fake opener, stop; tier 4 between two devices.

### Sound Only

Cast only the audio, with no screen capture.

**To AirPlay TVs and speakers: built, not tested against real AirPlay
hardware.** Classic AirPlay audio (RAOP), implemented natively, Linux only. A
**Sound Only** checkbox in the sender's options applies when an AirPlay receiver
is selected (also OpenPlay, see below; disabled elsewhere, with a hover text).

- **Lives in:** `crates/protocols/openplay-airplay/src/raop/` (RTSP, SDP, RTP,
  uncompressed ALAC, RSA-OAEP/AES key handling, the receiver-TXT policy),
  `crates/media/openplay-pipeline/src/airplay_audio_pipeline.rs` (`pulsesrc`
  monitor → S16LE 44.1 kHz stereo → appsink),
  `crates/net/openplay-discovery/src/raop_lookup.rs` (`_raop._tcp` lookup),
  `crates/apps/openplay-sender/src/casting/airplay_audio.rs`.
- **Must not touch:** `fairplay.rs` (refuse FairPlay receivers instead) and
  `crates/media/openplay-capture` (no screen capture).
- **Proven by:** tier 2: `raop/tests.rs` runs whole sessions, clear and
  encrypted, against a fake receiver on localhost; the pipeline is run with
  `audiotestsrc` in `openplay-pipeline/tests/airplay_audio_pipeline.rs`. Tier 4
  (a real AirPlay device) is not done.
- **Follow-ups:** serve retransmit requests; RTSP Digest passwords; pairing /
  `auth-setup` for receivers that need it (newer Apple TVs set `sf` bit 9);
  check `Apple-Response`; a volume slider; AirPlay 2 buffered audio.

**To OpenPlay receivers: built, tier-2 tested, never tried between two
machines.** Linux sender only. The **Sound Only** checkbox (the same one, now
named exactly "Sound Only") is enabled for AirPlay and OpenPlay receivers; for
OpenPlay it forces "Share sound too" on and ignores Second Screen, crop and
quality. It is disabled for Miracast and off Linux (the CLI-level start reports
"Sound Only needs Linux").

- **How it works, with no wire change:** the sender builds a
  `SoundSenderPipeline` (audio source, Opus, `webrtcbin`, no screen-share
  portal, no encoder probe), so its SDP offer has an `m=audio` line and no
  `m=video` line. The receiver reads that (`offer_has_video` in
  `net/session.rs`) and shows a "Sound Only" card on the tile: sender name,
  volume slider, Mute, Stop. It needed no `PROTOCOL_VERSION` change, and the sender
  still advertises `video_codecs: ["h264"]` plus `audio_codecs: ["opus"]`, so
  the receiver's gate is untouched.
- **Consent is unchanged:** Allow, then the 6-digit code (or the remembered
  device's proof). The Allow prompt cannot say "Sound Only", because that needs
  a new wire field; it is deferred to the v3 envelope (#93). The card appears
  only after approval, once the offer is read.
- **Lives in:** `crates/media/openplay-pipeline/src/sound_sender_pipeline.rs`,
  `receiver_pipeline.rs` (`volume` element, `AudioControl`),
  `crates/apps/openplay-sender/src/casting/openplay/` (`mod.rs`, `session.rs`),
  `app/options.rs`, `crates/apps/openplay-receiver/src/net/` and
  `window/video.rs`.
- **Proven by:** tier 1 (`offer_has_video`, `AudioControl`, settings, the sound
  card in egui, an audio pad is not taken for video); tier 2
  `audio_only_arrives_without_video` in
  `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` (`audiotestsrc`,
  audio bytes arrive, zero video frames, no `m=video` in the offer). **Not
  done:** tier 3 by hand and tier 4 between two machines (real sound over
  Wi-Fi, real volume, reconnect). Do not say it works until then.
- **Known limits:** default audio output only (no device choice); the receiver's
  adaptive bitrate sends no hints for an audio-only session (no video stats);
  volume is not added to a tile that has video; no volume slider for AirPlay.

### Notice Sync

Phone notifications shown on the computer. Needs the Android app.

- **Touches today:** `crates/media/openplay-pipeline/src/webrtc.rs` (data
  channel); `crates/core/openplay-protocol`.
- **Will live in:** a notices module in `openplay-abilities`; the `Notifier`
  trait in `openplay-platform`; the `Notices` grant in `openplay-link`.
- **Must not touch:** storage. Notification text is never written to disk or
  logged. Calls are shown with Decline only; no call audio.
- **Proven by:** tier 2 with a fake notifier; tier 3 for the desktop
  notification service; tier 4 with a real phone.

### Remote View

See, and with a second permission control, another computer from another
network. Comes after Reach and Shared Keyboard and Mouse.

- **Touches today:** the same capture and pipeline crates as a cast, in
  reverse (`crates/media/openplay-capture`, `crates/media/openplay-pipeline`).
- **Will live in:** a remote view module in `openplay-abilities`, reusing the
  input module and `openplay-platform`'s `InputInjector`. Two separate grants
  in `openplay-link`: view, then control.
- **Must not touch:** no unattended mode, no address book, no start from the
  remote side alone. It must not add a second transport; it rides Reach.
- **Proven by:** tier 2 for the two-grant order; tier 4b (two machines on
  different networks).

### Reach (across networks)

The same OpenPlay session carried across the internet.

- **R0** needs no code: both machines on a VPN, then add the receiver by
  address, which the sender already offers (`crates/apps/openplay-sender`).
  mDNS discovery does not cross a VPN, so `crates/net/openplay-discovery` is
  not involved.
- **R1** — the receiver side is **built**: it detects a VPN address
  (Tailscale CGNAT `100.64.0.0/10`, or a `tailscale*`/`tun*`/`wg*`/`utun*`/`zt*`
  interface) in `crates/apps/openplay-receiver/src/window/netaddr.rs` and shows
  it on the waiting page, under "Not listed there?" (`window/waiting.rs`). Not confirmed across real
  networks. Still to do: label a VPN-reached receiver in
  `crates/apps/openplay-sender`. See [reach.md](reach.md).
- **R2** is **built, EXPERIMENTAL**, and never tried between two networks:
  `tools/openplay-relay` and `crates/net/openplay-reach` for the rendezvous,
  `net/reach.rs` in the receiver, `casting/openplay/reach.rs` in the sender. STUN
  in Reach mode only, and only a server the user names, through
  `WebRtcPeer::set_stun_server`. TURN is not built. See
  [relay-design.md](relay-design.md).
- **Must not touch:** the trust model. TLS, the certificate, Allow and the
  6-digit code run unchanged inside the relay's pipe, so the relay cannot read
  or impersonate. LAN casts stay host-candidate only (no STUN). The relay has
  no database and no accounts.
- **Proven by:** tier 2 for the relay's pairing and forwarding (two clients and
  the relay in one process); tier 4b on two different networks, including one
  strict-NAT pair for the TURN path.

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

A status icon with a small menu and a quick panel, on Linux, macOS and Windows.

- **Touches today:** `crates/apps/openplay-app` (the combined PC app and its
  eframe event loop), `crates/ui/openplay-ui` (palette; a light twin for
  window polish), and the sender and receiver app crates for the actions the
  menu triggers.
- **Lives in:** `crates/apps/openplay-app`: `tray_model.rs` (the menu, free of
  any tray library), `tray.rs` (Linux, `ksni`, its own thread) and
  `tray_native.rs` (macOS and Windows, `tray-icon` with `muda`, on the window's
  thread). The quick panel is not built.
- **Must not touch:** consent. The tray never offers **Allow** as a menu item;
  "someone wants to cast" opens the real prompt window. Closing the window
  hides it and does not quit; Quit really quits.
- **Proven by:** tier 3 on each of Linux (GNOME with the AppIndicator
  extension, and KDE), macOS and Windows: icon appears, menu casts and stops,
  a cast request opens the prompt.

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
binary, for scripts and hotkeys. Built; `list` has been run on a real network,
a real cast from the command line has not.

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
  Wi-Fi Direct Miracast (the command line browses mDNS only), and the window's
  quality, crop, sound and second-screen options (the command line uses the
  config file's bitrate and frame rate).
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

1. Check that `openplay-link`, data channels in `webrtc.rs` and the v3 envelope
   exist. If not, that is the work, not the ability.
2. Add the `Ability` variant and its grant rules in `openplay-link`: per
   session by default; "always" only for low-risk abilities, never for input
   or control.
3. Add the module in `openplay-abilities` (or a crate under
   `crates/abilities/`, only if it brings a heavy dependency). Create the
   folder in the same change as the code.
4. If it needs an OS service, add one small trait to `openplay-platform` with
   its Linux implementation **and** its fake in the same change. No stubs for
   other systems.
5. Wire the prompt and the stop switch in both app crates. The prompt is
   exclusive and named; Stop works on both devices.
6. Tests: tier 1 for the logic and any input sanitising; tier 2 with the fake
   platform covering request, prompt, grant, data, stop and a second asker
   getting `Busy`; a tier 1 check that the ability's content never reaches the
   logs.
7. Write down which tier-3 and tier-4 runs have been done, on which desktop and
   system. Until tier 4 is done, the docs say "built", not "works".
8. Run `scripts/check <crate>` for each crate you changed, then `scripts/check`.

## How to change one module without breaking the rest

**Keep the direction of dependencies.** Today's internal dependencies, read
from each crate's `Cargo.toml` (all sections, including dev and
target-specific ones):

| Crate | Depends on (internal) | Depended on by (directly or not) |
|---|---|---|
| `openplay-common` | none | `-capture` (Linux only), `-airplay`, `-sender`, `-receiver`, `-app` |
| `openplay-protocol` | none | `-signaling`, `-sender`, `-receiver`, `-app` |
| `openplay-crypto` | none | `-signaling` (dev only), `-sender`, `-receiver`, `-app` |
| `openplay-discovery` | none | `-sender`, `-receiver`, `-app` |
| `openplay-pipeline` | none | `-sender`, `-receiver`, `-app` |
| `openplay-ui` | none | `-sender`, `-receiver`, `-app` |
| `openplay-miracast` | none | `-sender`, `-app` |
| `openplay-dlna` | none | `-sender`, `-app` |
| `openplay-airdrop` | `-abilities`, `-protocol` (`-crypto` dev only) | none |
| `openplay-ipp` | `-abilities` | none |
| `openplay-capture` | `-common` (Linux only) | `-sender`, `-app` |
| `openplay-airplay` | `-common` | `-sender`, `-app` |
| `openplay-signaling` | `-protocol` (`-crypto` dev only) | `-sender`, `-receiver`, `-app` |
| `openplay-receiver` | `-common`, `-crypto`, `-discovery`, `-pipeline`, `-protocol`, `-signaling`, `-ui` | `-app` |
| `openplay-sender` | `-airplay`, `-capture`, `-common`, `-crypto`, `-discovery`, `-miracast`, `-pipeline`, `-protocol`, `-signaling`, `-ui` | `-app` |
| `openplay-app` | `-capture`, `-common`, `-crypto`, `-discovery`, `-pipeline`, `-receiver`, `-sender`, `-ui` | none |
| `openplay-sender` | `-airplay`, `-capture`, `-common`, `-crypto`, `-discovery`, `-dlna`, `-miracast`, `-pipeline`, `-protocol`, `-signaling`, `-ui` | `-app` |
| `openplay-app` | `-capture`, `-common`, `-pipeline`, `-receiver`, `-sender`, `-ui` | none |
| `openplay-abilities` | `-crypto`, `-protocol` | `-ipp`, `-local-send`, `-pipeline`, `-sender`, `-receiver`, `-app`, `openplay-nekodrop-plugin` |

Re-derive it with
`cargo tree -i <crate> --workspace -e normal,build,dev --prefix none` (add
`--target all` to include other systems' dependencies) whenever a manifest
changes; `scripts/check <crate>` reads the same edges from the manifests.

Rules that keep this working:

- Library crates never depend on an app crate. Only `crates/apps/` sits on top.
- The planned crates slot in below the apps: `openplay-platform` depends on no
  other OpenPlay crate except possibly `-common`; `openplay-link` on `-crypto`
  and `-protocol`; `openplay-abilities` on `-link`, `-platform` and
  `-protocol`. No ability depends on `crates/protocols/`, and `-platform`
  never depends on `-link` or `-abilities`.
- A manifest lists what is actually used. Drop a call path, drop the
  dependency.

**Test what you changed and what sits above it.** `scripts/check <crate>` runs
fmt, clippy (`-D warnings`) and tests for that crate plus every crate that
depends on it. So a change in `openplay-protocol` also runs `-signaling`,
`-sender`, `-receiver` and `-app`; a change in `openplay-ui` runs the three app
crates. Before pushing, run `scripts/check` with no argument: it runs what CI
runs.

**What CI runs** (`.github/workflows/ci.yml`; details in
[contributing.md](contributing.md#ci-jobs)):

| Job | Commands |
|---|---|
| Check & Lint | `cargo fmt --all -- --check`, then `cargo clippy --locked --all-targets --all-features -- -D warnings` |
| Test | `cargo test --locked --all` |
| Cross-platform check (macOS, Windows) | `cargo check --locked --all-targets --workspace` minus `-pipeline`, `-sender`, `-receiver`, `-app`; on macOS those four are checked too |
| Windows build and test | GStreamer from `.github/actions/windows-deps`, then `cargo clippy --locked --all-targets --all-features -- -D warnings` and `cargo test --locked --all --no-fail-fast` |
| MSRV (1.88.0) | the same portable `cargo check` on Rust 1.88.0 |
| Build Release | `cargo build --locked --release`, then `packaging/build-deb.sh dist`; runs only after Check & Lint and Test pass |

A new library crate is covered by the cross-platform and MSRV jobs
automatically. Add it to their `--exclude` lists only if it needs GStreamer or
PipeWire, and say why in the workflow comment.
