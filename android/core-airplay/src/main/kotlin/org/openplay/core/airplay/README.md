# android/core-airplay/src/main/kotlin/org/openplay/core/airplay

The JNI declarations of the Rust AirPlay receiver and the events it reports.

- `AirPlayEvent.kt`: The events the Rust receiver reports, one text line each, and `parse`, which reads a line or skips one it does not know.
- `AirPlayNative.kt`: The `external` methods bound to the Rust JNI functions (start, stop, events, the answer to a prompt, frames, release times, statistics), and `load`, which loads the library from an absolute path.

For status and usage see [android/core-airplay/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
