// The frames and state machines of Shared Clipboard and Quick Send on their
// WebRTC data channels, in plain Kotlin with no Android classes and no library
// beyond the JDK (the JSON of the frames is read by our own strict reader,
// StrictJson.kt). WebRTC itself is not here: the app plugs its data channel in
// through `DataChannel`. The tests replay ../fixtures/links (fixtures/README.md).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // `checkName` and `isHiddenOrMisleading`: the one rule for names shown on a prompt.
    implementation(project(":core-protocol"))

    testImplementation(libs.kotlinx.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// The vectors are read from the repository's fixtures/ directory, never copied.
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
