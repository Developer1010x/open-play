# openplay-airplay-rx-jni

OpenPlay's Rust AirPlay receiver ([`openplay-airplay-rx`](../openplay-airplay-rx/README.md))
for the Android app, over JNI: an iPhone, iPad or Mac mirrors its screen to an
Android phone, tablet or board.

> **Status: one real cast.** On 25 December 2026 one Apple device paired with
> the code and mirrored to a Lenovo TB-X304L (Android 8.1) through this crate
> (`docs/evidence/android-airplay/`). Picture only: sound is not built. The
> facade has host tests, and the JNI functions are called from a desktop JVM by
> `android/core-airplay`'s tests.

## What is in it

- `facade.rs`: a numeric handle per running receiver, events as text lines,
  frames copied into the caller's buffer. All the rules are here: only
  `decide` answers a prompt, a prompt taken down is Deny, names from a device
  are cleaned, frames reach the decoder only from a keyframe on, queues are
  bounded.
- `jni_api.rs`: one `Java_org_openplay_core_airplay_AirPlayNative_*` function
  per method of `android/core-airplay`'s `AirPlayNative`. It converts arguments
  and nothing else; errors and panics become `RuntimeException`s.

The Kotlin declarations are `android/core-airplay/src/main/kotlin/org/openplay/core/airplay/AirPlayNative.kt`;
the class name, package and signatures must match the symbols here.

## Where the method comes from

The open-source AirPlay receiver for Android by jqssun
([android-airplay-server](https://github.com/jqssun/android-airplay-server),
GPL-3.0) runs UxPlay's C behind JNI, decodes with `MediaCodec` onto a surface
and releases each frame at a time made from the sender's timestamp. OpenPlay
does the same with its own Rust port in place of the C, its own gate (Allow,
then a code) in front, and one copy of each frame (into the codec's own input
buffer) in place of a Java array per frame. No code is copied from that
project; the decoder options in `AirPlayDecoder.kt` follow the list it and
moonlight-android use.

## Build

    scripts/android-jni-build            # arm64-v8a, armeabi-v7a and x86_64, into the app's jniLibs
    cargo test -p openplay-airplay-rx-jni
