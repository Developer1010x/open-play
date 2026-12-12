# openplay-pipeline

GStreamer pipeline construction for all screen casting paths. Wraps GStreamer element creation, linking, and lifecycle management behind typed Rust structs.

## Pipelines

**`SenderPipeline`** (WebRTC sender)
`[capture] → videoconvert → videorate → capsfilter(NV12, fps) → [videocrop] → [videoscale → capsfilter] → queue → encoder → h264 capsfilter → rtph264pay → rtp capsfilter → queue → webrtcbin`

The bracketed parts are added only for cropping or the Light preset.
`add_audio()` (before `start()`) adds
`pulsesrc → queue → audioconvert → audioresample → opusenc → rtpopuspay → rtp capsfilter → webrtcbin`.
`system_audio_source()` gives the Linux source; other platforms return an error.

**`ReceiverPipeline`** (WebRTC receiver)
Video: `webrtcbin → queue → rtph264depay → h264parse → decoder → videoconvert → rgba capsfilter → appsink`
Sound: `webrtcbin → queue → rtpopusdepay → opusdec → audioconvert → audioresample → autoaudiosink`

**`AirPlaySenderPipeline`**
`[capture] → videoconvert → videorate → capsfilter(NV12, fps) → queue → encoder → h264parse → h264 capsfilter → appsink`

**`MiracastSenderPipeline`**
`[capture] → videoconvert → videorate → capsfilter(NV12, fps) → queue → encoder → h264parse → mpegtsmux(align=7) → rtpmp2tpay → udpsink`

AirPlay and Miracast have no sound, crop or scaling.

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

## Initialisation

`openplay_pipeline::init()` must be called once before constructing any pipeline. It calls `gstreamer::init()`.

## Tests

```bash
cargo test -p openplay-pipeline
```
