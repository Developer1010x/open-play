# An Apple device mirrors to the Android board build, 25 December 2026

The first cast from a real Apple device to OpenPlay's own AirPlay receiver in
Rust (`crates/protocols/openplay-airplay-rx`), running inside the Android app
(`openplay-airplay-rx-jni`, `android/core-airplay`, the board build's
"Receive from Apple devices" page).

- **Receiver:** Lenovo TB-X304L tablet, Android 8.1 (API 27), Snapdragon 425,
  board build (debug), hardware decoder `OMX.qcom.video.decoder.avc`.
- **Sender:** the maintainer's Apple device on the same home Wi-Fi. Model and
  OS version were not recorded.
- **Who watched:** the maintainer, who tapped Allow and typed the code, and
  said afterwards: "no issues it connected and was bit smoooth".

`cast-2026-12-25.log` is the tablet's logcat for tag `OpenPlayAirPlay`, with the
tablet's address and the session number replaced. It holds request names, body
lengths and reply codes, and one line of pacing numbers a second: no code, key,
name or picture.

What it shows:

- The device asks for a code and **closes that connection within a few milliseconds**
  (`conn 1 closed`), then sends the typed code on a new one (`conn 2`). An
  earlier build took the prompt down when the first connection closed, so the
  code "blipped" and nothing could pair; `gate.rs` now keeps the attempt for the
  device.
- Pairing with the code, pair-verify, FairPlay (`/fp-setup` twice) and SETUP
  all answered 200, and the mirror stream gave 2,359 frames in 47 seconds with
  none unreadable after decryption and none dropped.
- Pacing in that run, with the hold limited to 40 ms: the hold sat at the
  limit and 376 frames (16%) missed their slot. The limit is now 150 ms and the
  percentile 97; **that build has not been measured yet.**

Not tried: sound (not built), a remembered device, a second device while one
casts, an iPhone and a Mac separately, any phone build.
