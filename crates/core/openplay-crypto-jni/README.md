# openplay-crypto-jni

The approval-code exchange and the remembered-device check of
[`openplay-crypto`](../openplay-crypto/README.md) (`pairing.rs`) for the Android
app, over JNI. Issue #184, APK step A1.

> **Status: built; tested on the host, from a desktop JVM, and in the Android app
> on an x86_64 emulator. Never tried on an arm64 phone.** The facade
> (`src/facade.rs`) has unit tests, including tests against the real
> `openplay-crypto` crate. The JNI functions have been called from Java 17 on
> macOS by a local smoke test, not committed (a Java file that declares the
> methods below and exits non-zero on any wrong answer). The app loads the
> library in `ReceiverController.kt` (see [android/README.md](../../../android/README.md)).

## What is in it

- `pairing.rs` itself, compiled in unmodified with `#[path]` (as the wasm spike
  in `docs/browser-sender.md` does). Its own unit tests run in this crate too.
  Not a dependency on `openplay-crypto`: that would bring rustls and rcgen, and
  with them ring and aws-lc-sys, into the Android build. `openplay-crypto` is a
  dev-dependency on non-Android hosts only, so tests can compare the two.
- `facade.rs`: opaque handles, bytes in and out, an error code for every
  failure. All the rules are here.
- `jni_api.rs`: one `Java_org_openplay_core_crypto_Pairing_*` function per
  method below. It converts arrays and nothing else.

Not wrapped: `PairedStore` (the app keeps remembered secrets in its own private
storage) and the certificate (the app has its own TLS stack). There is no
function that takes a code for the receiver: the receiver's code is made inside
its handle.

## Kotlin declarations

Put these in `org/openplay/core/crypto/Pairing.kt`. The class name and package
must match exactly, or the JVM cannot find the functions.

```kotlin
package org.openplay.core.crypto

object Pairing {
    init { System.loadLibrary("openplay_crypto_jni") }

    const val SENDER = 0
    const val RECEIVER = 1

    @JvmStatic external fun randomHex(): ByteArray
    @JvmStatic external fun senderIdFor(installId: ByteArray, receiverFingerprint: ByteArray): ByteArray

    // Code exchange
    @JvmStatic external fun startReceiver(ownFingerprint: ByteArray): Long
    @JvmStatic external fun startSender(typedCode: ByteArray, receiverFingerprint: ByteArray): Long
    @JvmStatic external fun code(handle: Long): ByteArray
    @JvmStatic external fun message(handle: Long): ByteArray
    @JvmStatic external fun finish(handle: Long, peerMessage: ByteArray)
    @JvmStatic external fun makeProof(handle: Long): ByteArray
    @JvmStatic external fun checkProof(handle: Long, proof: ByteArray): Boolean
    @JvmStatic external fun rememberedSecret(handle: Long): ByteArray

    // Remembered device
    @JvmStatic external fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray): Long
    @JvmStatic external fun authNonce(handle: Long): ByteArray
    @JvmStatic external fun authSetPeerNonce(handle: Long, peerNonce: ByteArray)
    @JvmStatic external fun authProof(handle: Long): ByteArray
    @JvmStatic external fun authCheck(handle: Long, proof: ByteArray): Boolean

    // Both kinds
    @JvmStatic external fun free(handle: Long)
}
```

The same in Java: `public static native long startReceiver(byte[] ownFingerprint);`,
`public static native void finish(long handle, byte[] peerMessage);`,
`public static native boolean checkProof(long handle, byte[] proof);`, and so on,
with `ByteArray` as `byte[]`, `Long` as `long`, `Int` as `int`, `Boolean` as
`boolean`, and no return as `void`. A Java class `org.openplay.core.crypto.Pairing` declaring exactly these is all
a caller needs.

**Every byte array is ASCII text**, exactly what `pairing.rs` uses: the code is
`"123456"`, the fingerprint is any case with or without colons, messages,
proofs and nonces are lower-case hex as they go on the wire
(`receiver_pub_ecdh`, `sender_pub_ecdh`, `pin_proof`, `confirm`, `nonce`,
`proof`), and the remembered secret is hex. Convert with
`String(bytes, Charsets.US_ASCII)` and `text.toByteArray(Charsets.US_ASCII)`.
Arrays rather than strings so the app can `fill(0)` the code and the secret when
done; a `String` cannot be wiped.

## Order of calls

Code, receiver (as `crates/apps/openplay-receiver/src/net/gate.rs`):
`startReceiver(ownFingerprint)` → show `code(h)` → send `message(h)` as
`receiver_pub_ecdh` → on `pairing_response`: `finish(h, senderPubEcdh)` →
`checkProof(h, pinProof)` → if true, send `makeProof(h)` as `confirm` and save
`rememberedSecret(h)` → `free(h)`. For a new Allow, a new handle: it has a new
code.

Code, sender (as `crates/apps/openplay-sender/src/casting/openplay/handshake.rs`):
on `pairing_challenge`: `startSender(typedCode, receiverFingerprint)` →
`finish(h, receiverPubEcdh)` → send `message(h)` and `makeProof(h)` →
on `pairing_confirm`: `checkProof(h, confirm)` → if true, save
`rememberedSecret(h)` → `free(h)`.

Remembered, receiver: `authStart(RECEIVER, secret, ownFingerprint)` → send
`authNonce(h)` in `auth_challenge` → on `auth_response`:
`authSetPeerNonce(h, nonce)` → `authCheck(h, proof)` → if true, send
`authProof(h)` in `auth_confirm` → `free(h)`.

Remembered, sender: on `auth_challenge`: `authStart(SENDER, secret,
receiverFingerprint)` → `authSetPeerNonce(h, nonce)` → send `authNonce(h)` and
`authProof(h)` in `auth_response` → on `auth_confirm`: `authCheck(h, proof)` →
`free(h)`.

## Rules the handles keep

- **One guess.** The first `checkProof` / `authCheck` spends the guess. After
  `false`, every call but `free` fails with `SPENT`; a second check fails with
  `SPENT` even if the first said `true`. Start a new handle, with a new Allow.
- **A receiver's code belongs to one handle.** `startReceiver` makes it; it
  cannot be passed in, so two receiver handles never check one code. `code(h)`
  stops working once the proof is checked. A sender handle never gives its
  typed code back (`WRONG_STATE`).
- **A receiver proves second.** `makeProof` and `authProof` on a receiver
  handle fail with `WRONG_STATE` until the sender's proof has checked out, so a
  receiver never proves anything to an unproven sender. A sender may prove first.
- `rememberedSecret` works only after a `true` from `checkProof`.
- Each handle makes its own nonce, and takes the other end's once
  (`authSetPeerNonce` a second time is `WRONG_STATE`).
- **Free every handle exactly once.** A second `free`, or any call with a freed
  or made-up handle, fails with `UNKNOWN_HANDLE`. Handles are never reused.
  Calling a code-exchange method on a remembered handle, or the other way
  round, is `WRONG_STATE`.

## Errors

A failure throws `java.lang.RuntimeException` with a message beginning
`Rust error: openplay pairing error <n> <NAME>`. A panic in Rust throws
`RuntimeException("Rust panic: ...")` instead of crashing the app. A `null`
array argument also throws.

| n | NAME | Meaning |
|---|---|---|
| 1 | `UNKNOWN_HANDLE` | never issued, or already freed |
| 2 | `WRONG_STATE` | called out of order, or on the other kind of handle |
| 3 | `SPENT` | the one guess is used, or an earlier `finish` failed: start again |
| 4 | `BAD_INPUT` | not ASCII, side not 0 or 1, code not six digits, empty nonce |
| 5 | `BAD_PEER_MESSAGE` | the other end's message is not a SPAKE2 message |
| 6 | `PANIC` | internal (panics are reported as `Rust panic:`) |

A `finish` that fails reports why (`BAD_PEER_MESSAGE`, or `BAD_INPUT` for
non-ASCII), not `SPENT`; the handle is spent all the same, so every later call
on it but `free` returns `SPENT`.

## Secrets

Copies of the code, the remembered secret and the arrays passed in are wiped on
drop (`zeroize`), including when a handle is freed. The SPAKE2 state and session
key inside `pairing.rs` are not: neither type implements `Zeroize`, their fields
are private to `pairing.rs`, and this crate does not edit that file. Whether the
`spake2` crate wipes its own state is UNKNOWN. The Java arrays are the app's to
wipe.

## Build and test

```sh
cargo test -p openplay-crypto-jni              # facade, pairing.rs, and against openplay-crypto
cargo build -p openplay-crypto-jni --release   # host: libopenplay_crypto_jni.{so,dylib}
```

For Android, `scripts/android-jni-build` (needs an NDK).
