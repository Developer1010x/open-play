# crates/media/openplay-captions

On-device live captions, core logic only: the engine trait, the pinned-model check, the caption text sanitiser and the bounded audio queue. It needs no GStreamer and no UI. No audio and no caption text goes into `Debug` output, errors or logs.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The manifest. The `whisper` feature adds the whisper.cpp engine and the `download` feature adds the model downloader; neither is on by default. |
| `src/` | The library: see [src/README.md](src/README.md). |
| `tests/` | Integration tests: see [tests/README.md](tests/README.md). |

Status: captions are off by default and are not in any release build (`docs/live-captions-design.md`).

Design: [`docs/live-captions-design.md`](../../../docs/live-captions-design.md). The crates beside this one: [crates/media](../README.md).
