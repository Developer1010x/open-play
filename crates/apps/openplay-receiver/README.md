# openplay-receiver

The receiver program.

> **Status:** advertises over mDNS, asks **Allow / Deny**, shows a 6-digit code,
> then shows the video and plays sound. Nothing records it working with a sender
> on a second machine. AirPlay receiving has two switches, both off by default:
> OpenPlay's own receiver (Allow and a code; never tried with an Apple device on
> the desktop) and, on Linux, UxPlay (its own window and PIN, not the Allow
> gate; tried once with one iPhone, see
> [docs/uxplay-wiring.md](../../../docs/uxplay-wiring.md)). Miracast receiving
> is not built.

## Running

```bash
cargo run -p openplay-receiver
# or after build:
./target/release/openplay-receiver

# Options:
openplay-receiver --name "Living Room TV"   # shown in the window and advertised over mDNS
openplay-receiver --port 9000               # override signalling port
openplay-receiver --fullscreen              # start in fullscreen
openplay-receiver --config /path/to/config.toml
```

## Using it

- Waiting page: shows the name, "Ready" and three steps for the other device.
  **Not listed there?** opens the address and port, for a sender which cannot
  discover it. **More** opens the rest: receiving from iPhone and Mac, Reach,
  forgetting remembered devices, stats, settings and shortcuts. While Reach or
  receiving from iPhone and Mac is on, the page shows that (and the ID or code)
  with **More** closed.
- When something went wrong the page says what happened and what to do; the
  reason as the program words it is under **Details**, and in the log.
- Text and buttons grow with a large window. A page that is higher than the
  window scrolls. Of a question only the answers scroll: the name and every
  warning stay in sight.
- **Allow**, then read out or type the code on the sender. "Remember this device"
  skips the code next time, never the Allow button.
- **Forget remembered devices** appears under **More** when something is
  remembered.
- F11, F or double-click on the video for fullscreen; Esc to leave.
- S shows the stats overlay (picture size, fps, video Mbps, audio kbps).
- More keys: M mute, D drawing, Ctrl+Z undo, Ctrl+Backspace clear, N and P the
  next and previous sender large, Ctrl+Comma settings, F1 the list. All can be
  changed under **More**, **Settings** on the waiting page (`[shortcuts]` in the config).
  No key answers Allow, the code or a files question.
- **More**, **About OpenPlay** on the waiting page says what OpenPlay is, the ways
  to connect and the features (the text is in `openplay-ui`).
- With several senders: **Make large** puts one sender's tile large and the
  others in a strip below it; a tap on a strip tile swaps it in, **Even grid**
  goes back. **Stop** on a tile removes that sender.
- Over the picture: **Stop**, **Draw** and **Fullscreen**, with Mute and the
  volume at the top. **More** adds **Second screen** and **Show stats**. All of it
  goes away a few seconds after the last movement.
- While Pick Up is on for a device, the box with **Send link** and **Stop Pick
  Up** stands below Mute, at the top right. It stays there for as long as Pick Up is on.
- **Draw** lets whoever is at the screen draw over the video with touch or
  mouse: pick a colour, **Undo** the last line, **Clear** all. Lines stay on
  their spot of the picture when the window is resized, go when that sender
  leaves, and are never sent to the sender or saved.
  Not tested on a real touch board.

## Room mode (boards and meeting rooms)

Not tested on a real board. Set in `config.toml`, or better in the system-wide
file IT deploys:

```toml
# /etc/openplay/receiver.toml (Linux). Keys here win over the user's
# config.toml and over --name/--port. Same keys, same validation.
display_name   = "Room 4.12"
room_mode      = true
room_admin_pin = "2468"   # 4 to 12 digits
```

- The window starts fullscreen. Esc, F11, F and the window's close open a PIN
  pad instead; double-click and the Fullscreen buttons do nothing. The right
  PIN unlocks until **Lock room
  mode** is pressed or the screen sits idle. Five wrong PINs lock the pad for a
  minute.
- With `room_mode = true` and no PIN, room mode stays off and the waiting page
  says why: it does not lock you out.
- The waiting page shows the name and the steps in large text (the address is
  under **Not listed there?**), and dims after
  5 minutes idle. A touch, a key or a sender asking wakes it; the waking touch
  is meant to land on the dim layer, not a button under it.
- Room mode never accepts a sender. **Allow** and the code work exactly as
  without it.
- With `room_mode = true` the receiver does not share its clipboard (Shared
  Clipboard is answered "not supported"), because text would stay on the board
  for the next guest. Pick Up is refused too, because a browser would be a way
  out of the locked window. This holds in the combined app too, and without a PIN.
- The PIN is stored as plain text, so the system file should be readable only by
  the receiver's user (`chmod 640`, group of that user).
- Autostart: copy `data/autostart/org.openplay.OpenPlay.Receiver.desktop`
  (installed by the .deb under `/usr/share/doc/openplay/examples/autostart/`) to
  `/etc/xdg/autostart/`.
- Only the `openplay-receiver` binary has room mode; the combined `openplay` app
  ignores it. Alt+Tab and other window-manager keys are not blocked: use a kiosk
  session on the board for that.

## Pictures of the pages

`examples/ui_shots.rs` saves a picture of every page and question, drawn with
made-up data and no network:

```bash
cargo run -p openplay-receiver --features probe --example ui_shots -- 1280 720 /tmp/shots
```

## Code layout

**`main.rs`** — arguments, config, GStreamer, then `app::run`.

**`app.rs`** — starts the network side, then the window.

**`net/`** — `mod.rs` (startup, advertisement), `gate.rs` (Allow, then the code or remembered secret), `session.rs` (messages, media, teardown), `files.rs` (Quick Send), `clipboard.rs` (Shared Clipboard), `abilities.rs` (what the window shows for touch control, webcam, notices and links), `input.rs` (touch control), `camera.rs` (Camera Link), `notices.rs` (Notice Sync), `link.rs` (Pick Up), `reach.rs` (Reach), `tests.rs`. Together: certificate, `ReceiverAdvertiser`, `SignalingServer` and the session loop: Allow, code or remembered secret, then `ReceiverPipeline` and the SDP answer. One prompt at a time and up to `max_screens` sessions; others get `Busy`.

**`window/`** — one file per page: `prompt.rs` (Allow/Deny and the code, security-relevant), `waiting.rs`, `errors.rs` (the words for each fault), `page.rs` (the column, text sizes and question frame they share), `scenes.rs` and `page_tests.rs` (every page with made-up data, and the layout tests on them), `video.rs` (tiles, controls, stats), `layout.rs` (grid and spotlight rectangles), `annotate.rs` (spotlight choice and drawing; `annotate/tidy.rs` tidies shapes), `question.rs` (which question is on screen), `files.rs` (Quick Send), `clipboard.rs` (Shared Clipboard), `phone.rs` (touch control, webcam and notices), `link.rs` (Pick Up), `apple.rs` (the UxPlay switch), `apple_rx.rs` (OpenPlay's own AirPlay receiver), `reach.rs` (Reach), `captions.rs` (caption toggle and band, feature `captions`), `actions.rs` (shortcuts and tray), `room.rs` (room mode: PIN pad, lock, dimming), `netaddr.rs` (finds a VPN address so the waiting page can show it — Reach R1, see [docs/reach.md](../../../docs/reach.md)); `mod.rs` holds the window state.

Remembered senders are in `paired-senders.json` (owner only) in the data
directory.

AirPlay receiving: `airplay_rx.rs` and `uxplay.rs`; see
[docs/airplay-rust-receiver.md](../../../docs/airplay-rust-receiver.md) and
[docs/uxplay-wiring.md](../../../docs/uxplay-wiring.md).
