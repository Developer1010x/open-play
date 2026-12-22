// The receiver's network side in plain Kotlin with no Android classes: its
// certificate and fingerprint, and the TLS WebSocket signaling server with the
// limits of crates/net/openplay-signaling/src/server.rs. No library beyond the
// JDK: TLS is javax.net.ssl, the WebSocket framing is ours (WebSocket.kt).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // The server hands out `SignalingMessage`s, so callers see core-protocol's types.
    api(project(":core-protocol"))

    testImplementation(libs.kotlinx.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// Shared vectors and the Rust sources the limits are checked against are read
// in place, never copied (fixtures/README.md).
val repoDir: File = rootProject.projectDir.resolve("..")
val fixturesDir: File =
    providers.gradleProperty("openplay.fixtures").map { file(it) }
        .getOrElse(repoDir.resolve("fixtures"))

// `-Popenplay.rustProbe=<path>` to the built `pinned_probe` example turns on
// RustClientInteropTest (scripts/android-net-interop builds it and passes it).
val rustProbe: String = providers.gradleProperty("openplay.rustProbe").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    inputs.file(repoDir.resolve("crates/net/openplay-signaling/src/server.rs")).withPropertyName("serverRs")
    inputs.file(repoDir.resolve("crates/net/openplay-signaling/src/lib.rs")).withPropertyName("signalingLibRs")
    inputs.property("rustProbe", rustProbe)
    if (rustProbe.isNotEmpty()) inputs.file(rustProbe).withPropertyName("rustProbeBinary")
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    systemProperty("openplay.repo", repoDir.canonicalPath)
    systemProperty("openplay.rustProbe", rustProbe)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
