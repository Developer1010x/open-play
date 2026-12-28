# android/core-crypto/src/test/kotlin/org/openplay/core/crypto

Tests of the pairing engine and of the remembered-senders file.

- `JniPairingEngineTest.kt`: Tests of `JniPairingEngine` against the real JNI library, and the `Jni` helper that loads it or skips the test.
- `PairedSendersFileTest.kt`: Tests that the file is read and written in the Rust format.
- `RustSenderInteropTest.kt`: A Rust sender probe against the Kotlin signaling server, session, gate and pairing engine over loopback TLS.

For status and usage see [android/core-crypto/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
