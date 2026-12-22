// Live captions on the Android receiver (issue #194) in plain Kotlin with no
// Android classes: the caption rules of crates/media/openplay-captions (text
// cleaning, the overlap rule, the bounded audio queue, the silence gate),
// checked against ../fixtures/captions, plus the parts the app's
// SpeechRecognizer adapter needs (16 kHz mono conversion, the availability rule,
// the controller). The adapter itself needs the SDK and lives in the app; see
// docs/live-captions-design.md, "Android (#194)".
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // `isHiddenOrMisleading`: one rule for hidden characters, shared with names.
    implementation(project(":core-protocol"))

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
