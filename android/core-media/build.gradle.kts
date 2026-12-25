// Receiving a cast's media on Android (docs/android-receiver-design.md, sections
// 3 and 17; issues #183 A0 and #188 A5): a WebRTC answerer over libwebrtc, held to
// H.264 and Opus, with trickle ICE both ways, a video sink and the numbers A0
// asks for. An Android library because libwebrtc is an AAR with native code; the
// pure modules (core-protocol, core-net, ...) stay free of it and of the SDK.
plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "org.openplay.core.media"
    compileSdk = 36

    defaultConfig {
        minSdk = 26
        // JUnit 3 on the platform's own runner, so the instrumented tests need no
        // AndroidX or other test library (android/README.md: no new dependency).
        testInstrumentationRunner = "android.test.InstrumentationTestRunner"
    }

    useLibrary("android.test.runner")
    useLibrary("android.test.base")

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    // SdpOffer, SdpAnswer and IceCandidate, and the answer's codec check.
    api(project(":core-protocol"))
    // WebRtcDataChannel implements core-links' DataChannel (#195-#197).
    api(project(":core-links"))
    // The one WebRTC dependency (libs.versions.toml says why this build).
    api(libs.webrtc.android)
}
