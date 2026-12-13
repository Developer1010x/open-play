# openplay-receiver

The receiver program.

> **Status:** advertises over mDNS, asks **Allow / Deny**, shows a 6-digit code,
> then shows the video and plays sound. Nothing records it working with a sender
> on a second machine. AirPlay and Miracast receiving are not built.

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

- Waiting page: shows the name, and the address and port for senders which cannot
  discover it.
- **Allow**, then read out or type the code on the sender. "Remember this device"
  skips the code next time, never the Allow button.
- **Forget remembered devices** appears when something is remembered.
- F11, F or double-click on the video for fullscreen; Esc to leave.
- S shows the stats overlay (picture size, fps, video Mbps, audio kbps).
- With several senders: **Make large** puts one sender's tile large and the
  others in a strip below it; a tap on a strip tile swaps it in, **Even grid**
  goes back. **Disconnect** on a tile removes that sender.
- **Draw** lets whoever is at the screen draw over the video with touch or
  mouse: pick a colour, **Undo** the last line, **Clear** all. Lines stay on
  their spot of the picture when the window is resized, go when that sender
  leaves, and are never sent to the sender or saved.
  Not tested on a real touch board.

## Code layout

**`main.rs`** — arguments, config, GStreamer, then `app::run`.

**`app.rs`** — starts the network side, then the window.

**`net/`** — `mod.rs` (startup, advertisement), `gate.rs` (Allow, then the code or remembered secret), `session.rs` (messages, media, teardown), `tests.rs`. Together: certificate, `ReceiverAdvertiser`, `SignalingServer` and the session loop: Allow, code or remembered secret, then `ReceiverPipeline` and the SDP answer. One prompt at a time and up to `max_screens` sessions; others get `Busy`.

**`window/`** — one file per page: `prompt.rs` (Allow/Deny and the code, security-relevant), `waiting.rs`, `video.rs` (tiles, controls, stats), `layout.rs` (grid and spotlight rectangles), `annotate.rs` (spotlight choice and drawing); `mod.rs` holds the window state.

Remembered senders are in `paired-senders.json` (owner only) in the data
directory.

For AirPlay receiving there is only a design document:
[docs/airplay-receiver-design.md](../../docs/airplay-receiver-design.md).
