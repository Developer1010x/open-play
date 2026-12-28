# android/core-media/src/main/kotlin/org/openplay/core/media

The media half of the Android receiver, over libwebrtc.

- `MediaEngine.kt`: libwebrtc for one process: the GL context video is decoded into, and the factory every `ReceiverMedia` makes its connection with.
- `MediaStats.kt`: The receiving numbers read from libwebrtc's statistics for the video.
- `ReceiverMedia.kt`: The media of one admitted sender: answers its offer, checks the answer's codecs, trickles ICE, hands video to a sink, and keeps or closes the data channels the sender opens.
- `WebRtcDataChannel.kt`: A data channel the sender opened, as `core-links`' `DataChannel`, with limits on message size and on what may wait.

For status and usage see [android/core-media/src/main/README.md](../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
