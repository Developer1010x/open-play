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
    // The interop test runs the real core-net SignalingServer behind the relay and
    // speaks signaling with core-protocol's codec. Tests only.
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

// `-Popenplay.rustRelay=<openplay-relay binary>` and
// `-Popenplay.rustReachProbe=<reach_probe example>` turn on RustRelayInteropTest
// (scripts/android-reach-interop builds both and passes them).
val rustRelay: String = providers.gradleProperty("openplay.rustRelay").getOrElse("")
val rustReachProbe: String = providers.gradleProperty("openplay.rustReachProbe").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    inputs.property("rustRelay", rustRelay)
    inputs.property("rustReachProbe", rustReachProbe)
    if (rustRelay.isNotEmpty()) inputs.file(rustRelay).withPropertyName("rustRelayBinary")
    if (rustReachProbe.isNotEmpty()) inputs.file(rustReachProbe).withPropertyName("rustReachProbeBinary")
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    systemProperty("openplay.rustRelay", rustRelay)
    systemProperty("openplay.rustReachProbe", rustReachProbe)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
