# openplay-receiver

The receiver binary.

> **Status:** advertises over mDNS, listens for TLS signalling connections, asks
> the user to **Allow** or **Deny** each cast, and displays the video. Nothing
> records it working with a sender on a second machine. A signalling connection
> that is silent for 120 seconds is closed, which is expected to end casts after
> about two minutes. AirPlay and Miracast receiving are not implemented.

## Running

```bash
cargo run -p openplay-receiver
# or after build:
./target/release/openplay-receiver

# Options:
openplay-receiver --name "Living Room TV"   # shown in the window and advertised over mDNS
openplay-receiver --port 9000               # override signalling port
openplay-receiver --config /path/to/config.toml
```

## Architecture

**`main.rs`** — parses CLI arguments, loads and validates `AppConfig`, initialises GStreamer and calls `app::run(config)`.

**`app.rs`** — starts the network side, then runs the egui window.

**`net.rs`** — loads or generates the certificate, registers `ReceiverAdvertiser`, binds `SignalingServer`, and runs the session loop: consent, then `ReceiverPipeline` and the SDP answer. One session or prompt at a time; others are refused as `Busy`.

**`window.rs`** — waiting page, consent prompt, connecting page, video and errors.

For AirPlay receiving there is a design document only:
[docs/airplay-receiver-design.md](../../docs/airplay-receiver-design.md).
