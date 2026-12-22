// Presenter drawing over the video (issue #193) in plain Kotlin with no Android
// classes: the rules of crates/apps/openplay-receiver/src/window/annotate.rs
// (strokes, pens, undo and clear, the limits, shape tidying) and of
// window/layout.rs (where the picture goes on screen), checked against the
// shared vectors in ../fixtures/drawing (fixtures/README.md). Drawing never
// leaves the screen, so there is no wire format here.
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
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
