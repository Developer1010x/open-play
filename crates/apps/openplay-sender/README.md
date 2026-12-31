# openplay-sender

The sender program. It finds receivers on the local network and casts the screen
to one of them by OpenPlay (WebRTC), AirPlay or Miracast.

> **Status:** all three paths are wired. OpenPlay casts have been tried by hand
> between two machines, none with the logs of both ends; AirPlay and Miracast
> are not confirmed on real hardware. See the [README](../../../README.md#status-what-works-and-what-has-been-seen-working).

## Running

```bash
cargo run -p openplay-sender
# or after build:
./target/release/openplay-sender

# Options:
openplay-sender --name "My Laptop"   # name shown to AirPlay and OpenPlay receivers
openplay-sender --config /path/to/config.toml
openplay-sender --pick-screen        # forget the remembered screen (Linux)
```

## What the window has

On the page itself:

- The list of screens, and **Not listed?**: by address (all three protocols), or with
  a Reach ID (experimental) for a receiver on another network
- One button, "Share to" and the name of the chosen screen; "Stop sharing" while it runs
- "Share sound too" (OpenPlay only, off by default), shown only where it can work
- What went wrong, and what to do next. The technical text is under "Details" and in
  the log

Under **More options**, with a line under each that says what it does or why it
cannot be used:

- Quality presets: Automatic, Smooth, Balanced, Sharp, Save data (720p, 20 fps, 2 Mbps)
- "Sound Only" (Linux; OpenPlay and AirPlay): sends the computer's sound, not
  the screen
- "Second Screen" (Linux, and EXPERIMENTAL on a Mac; OpenPlay only): an extra
  screen on the receiver. On a Mac the display is made with classes Apple
  does not document, in the size picked (1920 x 1080 for "Automatic"), and is
  removed when the cast is over. From a Mac one cast to one Android tablet is
  on record (31 December 2026, started from the command line, not from the
  window by a person); never to a
  desktop receiver
- "Send files..." and "Send a folder..." (Quick Send) with nothing shared
- "Stop by itself after a time" (off by default, so casts have no time limit)
- "Compress files while sending" (off by default, `compress_files`): Quick Send offers the receiver compressed files ([design](../../../docs/quick-send-compression.md)).
- "Pause notifications while sharing" (on by default, `do_not_disturb_while_casting`):
  KDE Plasma and GNOME only, restored when the last cast ends or the window
  closes. Not yet tried on a real desktop
- Choose another screen or window; cut pixels from the edges (OpenPlay only)

While sharing: a box for the code shown on the receiver, Quick Send, Shared Clipboard,
and under "Details" the frames per second, video Mbps, audio kbps, round trip and
encoder.

The 720p scaling of Save data works for OpenPlay only.

## Code layout

**`main.rs`** — arguments, GStreamer and config, then the window.

**`lib.rs`** — the sharing side as a library, also used by the PC app.

**`app/`** (`SenderApp`) — the egui window: `mod.rs` (state, browsers, frame), `list.rs` (receiver list), `options.rs`, `casts.rs` (start/stop), `cast_view.rs` (running casts, footer), `add_dialog.rs` (add by address), `reach_dialog.rs` (Reach ID), `errors.rs` (what is said when something fails), `made_up.rs` (made-up data for tests and pictures), `files.rs` (Quick Send), `clipboard.rs` (Shared Clipboard), `link.rs` (Pick Up), `media.rs` (play a file on a DLNA TV), `actions.rs` (shortcuts and tray). Runs the three mDNS browsers and Wi-Fi Direct discovery, keeps the list and starts casts on its tokio runtime.

**`casting/`** — `airplay.rs`, `airplay_audio.rs` (Sound Only to AirPlay), `miracast.rs`, shared `capture.rs`, and `openplay/` split into `connect.rs`, `handshake.rs` (Allow wait and code proof, security-relevant), `identity.rs`, `session.rs`, `files.rs`, `clipboard.rs`, `link.rs` (Pick Up) and `reach.rs`.
- `start_openplay_cast()` — capture, connect (pinned if discovered, unpinned if added by IP), approval by code or remembered secret, then `SenderPipeline` (or `SoundSenderPipeline` for Sound Only, which skips the screen capture), SDP and ICE. Reconnects if an approved session is lost.
- `start_airplay_cast()` — capture, `AirPlaySession`, `AirPlaySenderPipeline`.
- `start_miracast_cast()` — capture, RTSP negotiation, `MiracastSenderPipeline`.
- `start_miracast_p2p_cast()` (Linux) — forms a Wi-Fi Direct group first.

**`dnd.rs`** — Do Not Disturb while casting: Plasma's notification inhibition or GNOME's `show-banners`, behind a small trait with a test fake.

**`control.rs`** — `CastControl`, shared between window and cast: Stop, time limit, typed code and live numbers. **`pick_up.rs`** is its Pick Up part.

**`receiver_list.rs`** — one list type for receivers from all sources.

**`remembered.rs`** — receivers added by address, kept across restarts.

**`awake.rs`** — keeps the computer awake while it casts: `org.freedesktop.ScreenSaver` on Linux, the system's `caffeinate` on macOS, `SetThreadExecutionState` on Windows (never run on a Windows computer).

## Files and settings

Settings come from `AppConfig` (`openplay-common`). The data directory holds
`paired-receivers.json` (owner only), `sender-id` and `manual-receivers.json`.
