# openplay-pipeline

GStreamer pipeline construction for all screen casting paths. Wraps GStreamer element creation, linking, and lifecycle management behind typed Rust structs.

## Pipelines

**`SenderPipeline`** (WebRTC sender)
`[capture] → [videocrop] → videoscale → size capsfilter → videoconvert → videorate → capsfilter(NV12, fps) → queue → encoder → h264 capsfilter → rtph264pay → rtp capsfilter → queue → webrtcbin`

`videocrop` is there only when the size of the picture is known.
`add_audio()` (before `start()`) adds
`pulsesrc` (Linux; `wasapi2src` or `wasapisrc` with `loopback` on Windows, never run there) `→ queue → audioconvert → audioresample → opusenc → rtpopuspay → rtp capsfilter → webrtcbin`.
`system_audio_source()` gives the Linux source; other platforms return an error.

**`SoundSenderPipeline`** (WebRTC sender, "Sound Only")
`audio source → queue → audioconvert → audioresample → opusenc → rtpopuspay → rtp capsfilter → webrtcbin`, the same audio chain as `add_audio()` (it calls `attach_audio`). There is no capture, encoder or video pad, so the offer has no `m=video` line. Linux only in practice, because `system_audio_source()` is. Tested with `audiotestsrc` in `tests/webrtc_loopback.rs`.

**`ReceiverPipeline`** (WebRTC receiver)
Video: `webrtcbin → queue → rtph264depay → h264parse → decoder → videoconvert → rgba capsfilter → appsink`
Sound: `webrtcbin → queue → rtpopusdepay → opusdec → audioconvert → audioresample → volume → autoaudiosink`
`audio_control()` gives an `AudioControl` (volume 0 to 100, mute) for the `volume` element; values set early are applied when the audio pad appears.

**`AirPlaySenderPipeline`**
`[capture] → videoconvert → videorate → capsfilter(NV12, fps) → queue → encoder → h264parse → h264 capsfilter → appsink`

**`MiracastSenderPipeline`**
`[capture] → videoconvert → videoscale(add-borders) → videorate → capsfilter(NV12, fps, negotiated size) → queue → encoder → h264parse → mpegtsmux(align=7) → rtpmp2tpay → udpsink`

The AirPlay and Miracast video pipelines have no sound or crop; Miracast scales to the negotiated size. AirPlay sound is separate (`AirPlayAudioPipeline`).

`StreamCounters` gives the frame and byte totals for the live numbers.

## Encoder selection

`probe_best_encoder()` queries the GStreamer registry at runtime. Priority per platform:

- Linux: VA-API (`vah264enc` → `vah264lpenc` → `vaapih264enc`) → NVENC (`nvh264enc`) → x264
- macOS: VideoToolbox (`vtenc_h264`) → x264
- Windows: Media Foundation (`mfh264enc`) → NVENC → x264

All encoder configurations are applied through `configure_encoder()`, which sets low-latency properties appropriate for each encoder type.

## CaptureConfig

Carries the platform-specific capture parameters into pipeline constructors.

- Linux: `pw_fd` (PipeWire file descriptor), `node_id`, width, height, framerate
- `crop` and `max_height` (used by the OpenPlay pipeline only)
- Windows/macOS: no `pw_fd` or `node_id` (GStreamer elements handle capture internally)
- macOS: `display_id`, the `CGDirectDisplayID` of the display to capture. `None` is the main display, read by GStreamer's own element; a "Second Screen" sets it to its extra display, which `display_source.rs` reads through `openplay-capture` (an `appsrc`; pictures only when the screen changes, so the OpenPlay pipeline repeats the last one with `steady.rs`)

## Initialisation

`openplay_pipeline::init()` must be called once before constructing any pipeline. It calls `gstreamer::init()`.

## Tests

```bash
cargo test -p openplay-pipeline
```
