// The wire format and the receiver's gate, in plain Kotlin with no Android
// classes, so that the JVM unit tests can replay the shared vectors in
// ../fixtures (fixtures/README.md).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    implementation(libs.kotlinx.serialization.json)

    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// The vectors are read from the repository's fixtures/ directory, never copied.
// `-Popenplay.fixtures=<dir>` points a run at another copy (used to show that a
// changed vector makes the tests fail).
val fixturesDir: File =
    providers.gradleProperty("openplay.fixtures").map { file(it) }
        .getOrElse(rootProject.projectDir.resolve("../fixtures"))

tasks.test {
    useJUnitPlatform()
    inputs.dir(fixturesDir).withPropertyName("fixtures")
    // ReachGateFixturesTest reads the Reach prompt texts out of the Rust receiver.
    inputs.file(rootProject.projectDir.resolve("../crates/apps/openplay-receiver/src/window/prompt.rs"))
        .withPropertyName("promptRs")
    systemProperty("openplay.fixtures", fixturesDir.canonicalPath)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
