# crates/apps/openplay-receiver/src

The source of the receiver: the library (network sessions and the window that shows them) and the `openplay-receiver` binary.

| Name | What it holds |
|---|---|
| `lib.rs` | The library root: declares the modules and exports what the binary and the PC app use. |
| `main.rs` | The `openplay-receiver` binary: command line, config, the system-wide config, GStreamer start, then the window. |
| `app.rs` | Starts the network side and runs the egui window for the binary. |
| `net/` | Discovery, signaling, the Allow and code gate, the session loop and the abilities of a cast. |
| `window/` | The egui window, one file per page. |
| `airplay_rx.rs` | "Receive from iPhone, iPad or Mac" with OpenPlay's own AirPlay receiver (`openplay-airplay-rx`), behind the same Allow screen as OpenPlay senders. |
| `airplay_rx/` | Tests of `airplay_rx.rs`. |
| `uxplay.rs` | Runs the vendored UxPlay as a child process, with its own code, so Apple devices can mirror to this machine. |
| `uxplay/` | Tests of `uxplay.rs`. |
| `firewall.rs` | Help for a host firewall in front of UxPlay's ports (Linux): finds out whether `ufw` or `firewalld` is running and offers a rule for the local network. |
| `firewall/` | Tests of `firewall.rs`. |
| `captions.rs` | Live captions of one cast's sound: the runner, its states and the hub the window holds. Built with the `captions` feature. |
| `captions_model.rs` | The "Download model" step of live captions: what the window knows about getting the speech model, and the download thread. |
| `captions_download.rs` | The installer that downloads the pinned speech model into the models folder. Built with the `captions-download` feature. |
| `captions_whisper.rs` | The caption engine provider that uses whisper.cpp. Built with the `captions-whisper` feature. |
| `captions_loopback.rs` | A test: the caption tap of a `ReceiverPipeline` fed by an in-process WebRTC loopback. |

For status and usage see [the crate README](../README.md).
