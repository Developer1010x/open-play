# fixtures/crypto

Test vectors for pairing and certificate fingerprints. The keys in these files are test values made from fixed seeds, never real secrets. Written by `crates/core/openplay-crypto/src/pairing/fixtures.rs` and `crates/core/openplay-crypto/tests/fingerprint_fixtures.rs`. Read on the Kotlin side by `ReceiverIdentityTest` in `android/core-net` and `TargetAndTlsTest` in `android/core-sender`; `CryptoFixturesTest` in `android/core-protocol` explains how the exchange vectors are replayed.

| File | What it holds |
|---|---|
| `code_exchange.json` | Code exchanges with fixed randomness: the code, the fingerprint each side was given, both messages, the proofs, and whether each side accepts. |
| `remembered.json` | A remembered device: the secret, both nonces, both proofs, the checks that must pass or fail, and how a fingerprint is normalised. |
| `certificate_fingerprint.json` | `certificate_fingerprint` of DER bytes, as the text put in the `fp` TXT value, with the normalised form. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-crypto fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
