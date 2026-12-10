# openplay-pipeline

GStreamer pipeline construction for all screen casting paths. Wraps GStreamer element creation, linking, and lifecycle management behind typed Rust structs.

## Pipelines

**`SenderPipeline`** (WebRTC sender)
`[capture] → videoconvert → videorate → capsfilter(fps) → queue → encoder → h264 capsfilter → rtph264pay → rtp capsfilter → queue → webrtcbin`

**`ReceiverPipeline`** (WebRTC receiver)
`webrtcbin → [pad-added] → queue → rtph264depay → h264parse → decoder → videoconvert → rgba capsfilter → appsink`

**`AirPlaySenderPipeline`**
`[capture] → capsfilter(fps) → queue → encoder → h264parse → h264 capsfilter → appsink`
The appsink emits NAL units; the casting code reads them and sends them over the AirPlay mirror stream.

**`MiracastSenderPipeline`**
`[capture] → capsfilter(fps) → queue → encoder → h264parse → mpegtsmux(align=7) → rtpmp2tpay → udpsink`
Streams RTP/MPEG-TS over UDP to the Miracast receiver's IP and port.

The AirPlay and Miracast pipelines have no `videoconvert`, `videorate` or scaler. The comments in `sender_pipeline.rs` explain why the first two were needed for portal capture on the WebRTC path, so expect the same negotiation failure on the other two (not tested).

## Encoder selection

`probe_best_encoder()` queries the GStreamer registry at runtime. Priority per platform:

- Linux: VA-API (`vah264enc` → `vah264lpenc` → `vaapih264enc`) → NVENC (`nvh264enc`) → x264
- macOS: VideoToolbox (`vtenc_h264`) → x264
- Windows: Media Foundation (`mfh264enc`) → NVENC → x264

All encoder configurations are applied through `configure_encoder()`, which sets low-latency properties appropriate for each encoder type.

## CaptureConfig

Carries the platform-specific capture parameters into pipeline constructors.

- Linux: `pw_fd` (PipeWire file descriptor), `node_id`, width, height, framerate
- Windows/macOS: width, height, framerate only (GStreamer elements handle capture internally)

## Initialisation

`openplay_pipeline::init()` must be called once before constructing any pipeline. It calls `gstreamer::init()`.

## Tests

```bash
cargo test -p openplay-pipeline
```
