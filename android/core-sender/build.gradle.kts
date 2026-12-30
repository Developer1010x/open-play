// Sharing to an OpenPlay receiver (#190, #192), the sender's signaling side in
// plain Kotlin with no Android classes: the receiver target (discovered and
// pinned, or added by IP and unpinned, two types), TLS with the pin, the
// WebSocket client, and the Kotlin port of
// crates/apps/openplay-sender/src/casting/openplay/handshake.rs: a SessionAccept
// is believed only after the receiver has proved the code or the remembered
// secret. The pairing maths is the real pairing.rs through core-crypto's JNI.
// The media (libwebrtc, MediaProjection) is in the app's phone source set.
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // Every message is core-protocol's; `Pairing` (JNI) is core-crypto's.
    api(project(":core-protocol"))
    implementation(project(":core-crypto"))
    // A share through a relay: ReachTarget, the pipe and its wording. It brings
    // core-net, whose FedStream the connection runs over.
    api(project(":core-reach"))
    // The ability data channels (#191, #198, #199) are core-links' DataChannel.
    api(project(":core-links"))

    // The pin is tested against core-net's Kotlin signaling server; fixtures are JSON.
    testImplementation(project(":core-net"))
    testImplementation(libs.kotlinx.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// The vectors are read from the repository's fixtures/ directory, never copied.
val fixturesDir: File =
    providers.gradleProperty("openplay.fixtures").map { file(it) }
        .getOrElse(rootProject.projectDir.resolve("../fixtures"))

// `-Popenplay.jniLib=<libopenplay_crypto_jni>` and
// `-Popenplay.rustReceiver=<receiver_probe example>` turn on
// RustReceiverInteropTest (scripts/android-share-interop builds both).
val jniLib: String = providers.gradleProperty("openplay.jniLib").getOrElse("")
val rustReceiver: String = providers.gradleProperty("openplay.rustReceiver").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    inputs.property("jniLib", jniLib)
    inputs.property("rustReceiver", rustReceiver)
    if (jniLib.isNotEmpty()) inputs.file(jniLib).withPropertyName("jniLibBinary")
    if (rustReceiver.isNotEmpty()) inputs.file(rustReceiver).withPropertyName("rustReceiverBinary")
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    systemProperty("openplay.jniLib", jniLib)
    systemProperty("openplay.rustReceiver", rustReceiver)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
