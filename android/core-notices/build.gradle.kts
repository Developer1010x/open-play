// Notice Sync on the phone (issue #198) in plain Kotlin with no Android classes:
// the rules of crates/abilities/openplay-abilities/src/notice_sync, checked
// against the shared vectors in ../fixtures/notices (fixtures/README.md).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // `isHiddenOrMisleading`: one rule for hidden characters, shared with names.
    implementation(project(":core-protocol"))
    // `DataChannel` and `Outbox`: the `notices` channel is driven like Shared Clipboard's.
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
