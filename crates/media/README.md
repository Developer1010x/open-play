# crates/media

The crates that capture the screen, build the GStreamer pipelines and make captions. Each one is a library used by the apps.

| Name | What it holds |
|---|---|
| `openplay-capture/` | [openplay-capture](openplay-capture/README.md): platform abstraction for screen capture, one `CaptureSession` type on every operating system. |
| `openplay-pipeline/` | [openplay-pipeline](openplay-pipeline/README.md): GStreamer pipeline construction for all screen casting paths, and encoder selection. |
| `openplay-captions/` | [openplay-captions](openplay-captions/README.md): on-device live captions, core logic only. |

Status of each crate is in its own README. Project overview: [the repo root README](../../README.md).
