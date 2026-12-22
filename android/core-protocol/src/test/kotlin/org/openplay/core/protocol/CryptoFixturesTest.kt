package org.openplay.core.protocol

import org.junit.jupiter.api.Assertions.fail
import org.junit.jupiter.api.Disabled
import org.junit.jupiter.api.Test

/**
 * fixtures/crypto/code_exchange.json and remembered.json can only be replayed
 * through the real SPAKE2, which is the JNI library (`openplay-crypto-jni`, branch
 * feat/prajwall-apk-jni-crate). Until a JVM test can load it, these vectors are
 * checked by `cargo test -p openplay-crypto-jni` and were called from Java 17 by a local smoke test (see that crate's README).
 *
 * Disabled rather than faked: if someone enables it without wiring the library,
 * it fails.
 */
class CryptoFixturesTest {
    @Test
    @Disabled("needs libopenplay_crypto_jni; run cargo test -p openplay-crypto-jni")
    fun `crypto vectors replay through the JNI PairingEngine`() {
        fail<Unit>("not wired: load the JNI library and replay ${Fixtures.dir}/crypto through it")
    }
}
