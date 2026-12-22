// Camera Link on the phone (issue #191) in plain Kotlin with no Android classes:
// the rules of crates/abilities/openplay-abilities/src/camera_link (stream
// parameters, the frame queue, the watchdog, the session), checked against the
// shared vectors in ../fixtures/camera (fixtures/README.md). The camera itself
// (CameraX or Camera2 and MediaCodec) is the app's, behind `CameraCapture`.
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // `Abilities`, `Ability.CAMERA`: the computer's end needs the Camera grant.
    api(project(":core-abilities"))
    // `DataChannel` and `Outbox`: the `camera` channel is driven like Shared Clipboard's.
    api(project(":core-links"))

    testImplementation(libs.kotlinx.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// The vectors are read from the repository's fixtures/ directory, never copied.
// `-Popenplay.fixtures=<dir>` points a run at another copy.
val fixturesDir: File =
    providers.gradleProperty("openplay.fixtures").map { file(it) }
        .getOrElse(rootProject.projectDir.resolve("../fixtures"))

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
