# crates/media/openplay-captions/src

The source of `openplay-captions`. Every module is pure logic, except the two behind Cargo features.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list, the re-exports and the sample rate the engine is fed. |
| `engine.rs` | The `CaptionEngine` trait, and `FakeEngine`, a fake that tests can make fail. |
| `model.rs` | The pinned model table, and the size and SHA-256 check that runs before any engine opens a model file. |
| `text.rs` | Caption text hygiene: model output is cleaned and cut into lines that are drawn as plain text only. |
| `queue.rs` | The bounded audio queue between the GStreamer thread and the engine thread; when full it drops the oldest audio. |
| `commit.rs` | Decides which words of a decode are new, because decode windows overlap. |
| `pager.rs` | Shows text longer than the band a page at a time, so the start of a long sentence is not lost. |
| `watchdog.rs` | The realtime-factor watchdog: the caller measures decode times and acts on the `Verdict`. |
| `whisper.rs` | The whisper.cpp engine, behind the `whisper` feature. |
| `download.rs` | The "Download model" step, behind the `download` feature: fetches one pinned file from one pinned address and keeps it only if it is exactly that file. |

Status and usage: [the crate README](../README.md).
