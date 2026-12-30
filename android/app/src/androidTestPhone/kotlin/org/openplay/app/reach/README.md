# android/app/src/androidTestPhone/kotlin/org/openplay/app/reach

Reach on a device: what no JVM test can show.

| Name | What it holds |
|---|---|
| `ReachPipeTest.kt` | TLS and signaling over a pipe, both the server's end (`feed`) and the sender's (`SignalingConnection.over`), through the device's own TLS provider; and that libwebrtc takes the `stun:host:port` form. |

Status and usage: [the phone's instrumented tests](../../../../../README.md).
