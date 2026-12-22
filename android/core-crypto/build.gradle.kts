// The receiver's pairing crypto: `Pairing`, the native methods of the JNI crate
// crates/core/openplay-crypto-jni (pairing.rs, not rewritten in Kotlin), the gate's
// `PairingEngine` over them, and the remembered senders in Rust's file format.
// No Android classes. The JNI library is not built here: the tests that need it
// are skipped unless `-Popenplay.jniLib=<path>` names it
// (scripts/android-pairing-interop builds it and passes it).
plugins {
    alias(libs.plugins.kotlin.jvm)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    // `JniPairingEngine` and `PairedSendersFile` implement core-protocol's interfaces.
    api(project(":core-protocol"))
    implementation(libs.kotlinx.serialization.json)

    // RustSenderInteropTest runs the gate behind the real signaling server.
    testImplementation(project(":core-net"))
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

// `-Popenplay.jniLib=<path to libopenplay_crypto_jni.{so,dylib}>` turns on the
// tests that call Rust; `-Popenplay.rustSender=<path to pairing_probe>` (with it)
// turns on RustSenderInteropTest.
val jniLib: String = providers.gradleProperty("openplay.jniLib").getOrElse("")
val rustSender: String = providers.gradleProperty("openplay.rustSender").getOrElse("")

tasks.test {
    useJUnitPlatform()
    inputs.property("jniLib", jniLib)
    inputs.property("rustSender", rustSender)
    if (jniLib.isNotEmpty()) inputs.file(jniLib).withPropertyName("jniLibBinary")
    if (rustSender.isNotEmpty()) inputs.file(rustSender).withPropertyName("rustSenderBinary")
    systemProperty("openplay.jniLib", jniLib)
    systemProperty("openplay.rustSender", rustSender)
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
