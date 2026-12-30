# crates/media/openplay-pipeline/tests

Integration tests of `openplay-pipeline`. Most build real GStreamer pipelines in one process, with test sources in place of the screen.

| Name | What it holds |
|---|---|
| `webrtc_loopback.rs` | Two `webrtcbin`s in one process negotiate through `WebRtcPeer` and carry video. |
| `data_channel_loopback.rs` | Data channels open on a cast's peer connection and carry messages in both directions. |
| `data_only_loopback.rs` | A connection with no picture and no sound: the offer has a data section only, the channels open, and the receiver builds no video sink. |
| `quick_send_loopback.rs` | A Quick Send transfer over a real data channel. |
| `picture.rs` | What a cast looks like at the other end: where each pixel lands, its colour, how late it is, and how the picture lives through packet loss. |
| `pipeline_lifecycle.rs` | Each pipeline builds, runs on a test source, stops cleanly and is freed. |
| `pipeline_test.rs` | `CaptureConfig`'s fields, `EncoderType`'s names, labels and hardware flag, and the text of `PipelineError`. |
| `bitrate_live.rs` | `set_encoder_bitrate` changes what a running encoder produces. |
| `caption_tap.rs` | The caption tap of the receiver's audio chain, over an in-process WebRTC loopback. |
| `camera_link_pipeline.rs` | Camera Link's decode chain with real H.264 from `x264enc`. |
| `airplay_audio_pipeline.rs` | The AirPlay audio pipeline with `audiotestsrc` in place of the computer's sound. |
| `airplay_receive.rs` | The AirPlay receive pipeline decodes Annex B access units into RGBA frames of the right size. |

Status and usage: [the crate README](../README.md).
