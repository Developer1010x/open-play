// Reach (#99, #200), the client side, in plain Kotlin with no Android classes
// and no library beyond the JDK: the Reach ID, the relay's control messages
// (read by our own strict reader, StrictJson.kt), and parking at or connecting
// through a relay over the JDK's TLS and our own WebSocket client. A port of
// crates/net/openplay-reach. EXPERIMENTAL: never tried between two networks.
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // A RelayPipe is a core-net FedStream, so a receiver feeds it to its
    // SignalingServer; ReachPlace does that. Plain JDK, like this module.
    api(project(":core-net"))

    // The interop test runs the real Gate with the real pairing library (JNI).
    testImplementation(project(":core-crypto"))
    // The interop test connects with the app's own sender code.
    testImplementation(project(":core-sender"))
    testImplementation(libs.kotlinx.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// The vectors are read from the repository's fixtures/ directory, never copied.
val fixturesDir: File =
    providers.gradleProperty("openplay.fixtures").map { file(it) }
        .getOrElse(rootProject.projectDir.resolve("../fixtures"))

// `-Popenplay.rustRelay=<openplay-relay binary>`,
// `-Popenplay.rustReachProbe=<reach_probe example>` and
// `-Popenplay.jniLib=<libopenplay_crypto_jni>` turn on RustRelayInteropTest
// (scripts/android-reach-interop builds all three and passes them).
val rustRelay: String = providers.gradleProperty("openplay.rustRelay").getOrElse("")
val rustReachProbe: String = providers.gradleProperty("openplay.rustReachProbe").getOrElse("")
val jniLib: String = providers.gradleProperty("openplay.jniLib").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    inputs.property("rustRelay", rustRelay)
    inputs.property("rustReachProbe", rustReachProbe)
    if (rustRelay.isNotEmpty()) inputs.file(rustRelay).withPropertyName("rustRelayBinary")
    if (rustReachProbe.isNotEmpty()) inputs.file(rustReachProbe).withPropertyName("rustReachProbeBinary")
    inputs.property("jniLib", jniLib)
    if (jniLib.isNotEmpty()) inputs.file(jniLib).withPropertyName("jniLibBinary")
    systemProperty("openplay.jniLib", jniLib)
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    systemProperty("openplay.rustRelay", rustRelay)
    systemProperty("openplay.rustReachProbe", rustReachProbe)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
