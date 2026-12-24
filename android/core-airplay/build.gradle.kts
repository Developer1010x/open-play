// The Kotlin face of OpenPlay's Rust AirPlay receiver
// (crates/protocols/openplay-airplay-rx-jni): `AirPlayNative`, its native
// methods, and `AirPlayEvent`, the events it reports. No Android classes and
// no protocol code: AirPlay, pairing and FairPlay are the Rust crate's.
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// `-Popenplay.airplayJniLib=<path to libopenplay_airplay_rx_jni.{so,dylib}>`
// turns on the tests that call Rust (cargo build -p openplay-airplay-rx-jni).
val jniLib: String = providers.gradleProperty("openplay.airplayJniLib").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.property("airplayJniLib", jniLib)
    if (jniLib.isNotEmpty()) inputs.file(jniLib).withPropertyName("airplayJniLibBinary")
    systemProperty("openplay.airplayJniLib", jniLib)
    testLogging {
        events("failed", "skipped")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
