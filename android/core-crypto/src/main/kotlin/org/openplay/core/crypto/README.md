# android/core-crypto/src/main/kotlin/org/openplay/core/crypto

The JNI declarations for pairing, the pairing engine the gate uses, and the file of remembered senders.

- `JniPairingEngine.kt`: `core-protocol`'s `PairingEngine` implemented as one call per method on `Pairing`.
- `PairedSendersFile.kt`: The receiver's remembered senders, read and written in the file format of Rust's `PairedStore`; implements `RememberedSenders`.
- `Pairing.kt`: The `external` methods bound to the Rust JNI functions, and `load`, which loads the library from a given path.

For status and usage see [android/core-crypto/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
