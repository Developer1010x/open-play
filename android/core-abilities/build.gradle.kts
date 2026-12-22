// The ability rules shared by Quick Send, Shared Clipboard, Pick Up, Notice
// Sync and touch control (#195-#199), in plain Kotlin with no Android classes:
// the Ability set and its wire names, per-device grants and the one ability
// consent prompt. A port of crates/abilities/openplay-abilities (ability.rs,
// grants.rs, platform/mod.rs); the shared vectors in ../fixtures/abilities
// keep the two the same (fixtures/README.md).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // checkName, AbilityMessage and RememberedSenders are core-protocol's.
    api(project(":core-protocol"))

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
