//! OpenPlay's Rust AirPlay receiver (`openplay-airplay-rx`) for the Android
//! app, over JNI: an iPhone, iPad or Mac mirrors to an Android device.
//!
//! The shape follows the open-source AirPlay receiver for Android by jqssun
//! (`android-airplay-server`, GPL-3.0): the protocol runs in native code, the
//! app decodes with `MediaCodec` onto a surface and shows each frame at a time
//! made from the sender's timestamp. Two things differ. The protocol is
//! OpenPlay's Rust port and not UxPlay's C, and every cast passes OpenPlay's
//! Allow prompt and code (`openplay_airplay_rx::gate`). And frames are not
//! pushed up as Java arrays: the app's decoder thread hands its input buffer
//! down and the frame is copied into it once.
//!
//! All rules are in [`facade`], where host tests reach them; `jni_api` only
//! converts arguments. See README.md for the Kotlin declarations.
//!
//! **One real cast** with an Apple device (25 December 2026,
//! `docs/evidence/android-airplay/`).

pub mod facade;
mod jni_api;
