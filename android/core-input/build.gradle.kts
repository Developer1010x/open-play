// Touch control from the phone (issue #199), the sending half, in plain Kotlin
// with no Android classes: a port of SenderInput and the host's limits from
// crates/abilities/openplay-abilities/src/input, plus the phone's trackpad
// gestures, its release-everything rules and the `input` channel's messages
// (InputWire, InputChannel). Checked against the shared
// vectors in ../fixtures/input (fixtures/README.md).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // Ability (the grant must be for Input) and InputEvent are core-abilities'.
    api(project(":core-abilities"))
    // `DataChannel` and `Outbox`: the `input` channel is driven like Shared Clipboard's.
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
