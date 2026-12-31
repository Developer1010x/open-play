# crates/media/openplay-pipeline/src

The source of `openplay-pipeline`: one file for each pipeline, plus the parts they share.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list, the re-exports and `PipelineError`. |
| `sender_pipeline.rs` | `SenderPipeline`, the OpenPlay (WebRTC) sender: screen capture, H.264, RTP, `webrtcbin`. Also the system sound source and the Opus audio chain. |
| `sound_sender_pipeline.rs` | `SoundSenderPipeline`, the "Sound Only" sender: an audio source, Opus, `webrtcbin`, no video. |
| `data_only_pipeline.rs` | `DataOnlyPipeline`, the sender with no media: a `webrtcbin` alone, for a connection that carries data channels only. |
| `receiver_pipeline.rs` | `ReceiverPipeline`, the OpenPlay receiver: `webrtcbin`, H.264 decode to RGBA frames, Opus playback with volume, and the tap for captions. |
| `webrtc.rs` | `WebRtcPeer`, the WebRTC session layer: SDP offer and answer, trickle ICE, and `webrtcbin` signals turned into events. Also `stop_pipeline`, the one way a pipeline with a `webrtcbin` is stopped. |
| `data_channel.rs` | WebRTC data channels on the peer connection a cast already has, one channel for each ability. |
| `quick_send_channel.rs` | Lets a Quick Send transfer from `openplay-abilities` run on a real data channel. |
| `airplay_sender_pipeline.rs` | `AirPlaySenderPipeline`: the screen as H.264 in byte-stream form on an appsink. |
| `airplay_audio_pipeline.rs` | `AirPlayAudioPipeline`: this computer's sound as raw PCM on an appsink. |
| `airplay_receiver_pipeline.rs` | `AirPlayReceiverPipeline`: decodes the H.264 access units that `openplay-airplay-rx` hands over into RGBA frames. |
| `miracast_sender_pipeline.rs` | `MiracastSenderPipeline`: the screen as H.264 in MPEG-TS, in RTP, sent by UDP to the sink. |
| `camera_link_pipeline.rs` | Camera Link, the computer's end: H.264 from the phone goes in, raw video for a v4l2loopback device comes out. |
| `encoder.rs` | `EncoderType`, `probe_best_encoder`, encoder and bitrate settings, and the capture source and decoder element of each platform. |
| `capture_config.rs` | `CaptureConfig` and `Crop`: what a pipeline is told about the capture. |
| `bitrate.rs` | Adaptive bitrate: `BitrateController`, the receiver's decision of what the sender should encode at. |
| `pace.rs` | Spreads the packets of a large frame over a few milliseconds. |
| `steady.rs` | Makes a constant frame rate from a screen source that sends only what changed. |
| `frame_dump.rs` | A debugging aid of the receiver: with `OPENPLAY_DUMP_FRAME=<file>` it measures one decoded frame every two seconds, logs it and writes it small as a PPM. |
| `whole_pictures.rs` | After a lost packet, lets nothing reach the receiver's decoder until a whole keyframe, so the last good picture stays instead of a green or smeared one. |
| `stats.rs` | `StreamCounters`: counters of frames and bytes, read for live stats. |

Status and usage: [the crate README](../README.md).
