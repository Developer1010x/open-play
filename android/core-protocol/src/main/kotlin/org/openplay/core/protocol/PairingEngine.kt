package org.openplay.core.protocol

/**
 * The receiver's half of the approval-code exchange and of the remembered-device
 * check, as the JNI crate `openplay-crypto-jni` exposes `pairing.rs`
 * (its README, "Kotlin declarations" and "Rules the handles keep"; branch
 * feat/prajwall-apk-jni-crate). The shape is the same so the real
 * implementation is one line per method over `org.openplay.core.crypto.Pairing`.
 *
 * Every byte array is ASCII text: the code is `"123456"`, messages, proofs and
 * nonces are lower-case hex as on the wire, the secret is hex. Arrays, not
 * strings, so the code and the secret can be wiped.
 *
 * A failure throws (the JNI throws `RuntimeException`). The gate reads any
 * throw from [finish], [checkProof], [authSetPeerNonce] or [authCheck] as a
 * failed proof. It never reads one as a pass.
 */
interface PairingEngine {
    // ── Code exchange (receiver) ──

    /** A new handle with a fresh 6-digit code, made inside the handle. */
    fun startReceiver(ownFingerprint: ByteArray): Long

    /** The code to show. Stops working once the proof is checked. */
    fun code(handle: Long): ByteArray

    /** Our SPAKE2 message, sent as `receiver_pub_ecdh`. */
    fun message(handle: Long): ByteArray

    /** Takes the sender's `sender_pub_ecdh`. A failure spends the handle. */
    fun finish(handle: Long, peerMessage: ByteArray)

    /** Checks the sender's `pin_proof`. The first call spends the one guess. */
    fun checkProof(handle: Long, proof: ByteArray): Boolean

    /** Our `confirm`. Fails until [checkProof] said true. */
    fun makeProof(handle: Long): ByteArray

    /** The secret to remember. Only after [checkProof] said true. */
    fun rememberedSecret(handle: Long): ByteArray

    // ── Remembered device ──

    /** `side` is [RECEIVER] here. */
    fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray): Long

    /** Our nonce for the remembered-device check, to send to the sender. */
    fun authNonce(handle: Long): ByteArray

    /** Takes the sender's nonce. */
    fun authSetPeerNonce(handle: Long, peerNonce: ByteArray)

    /** Our proof. Fails on a receiver until [authCheck] said true. */
    fun authProof(handle: Long): ByteArray

    /** Checks the sender's proof. The first call spends the one guess. */
    fun authCheck(handle: Long, proof: ByteArray): Boolean

    // ── Both kinds ──

    /** Frees a handle. Exactly once per handle. */
    fun free(handle: Long)

    companion object {
        const val SENDER = 0
        const val RECEIVER = 1
    }
}

/**
 * Senders which may skip the code (never Allow), keyed by the sender-chosen
 * `sender_id`. The Rust receiver's `PairedStore` (`paired-senders.json`, 0600).
 * The Android app keeps it in app-private storage.
 */
interface RememberedSenders {
    /**
     * The saved secret (hex as ASCII bytes), or null. Returns a fresh copy that
     * the caller may wipe. The gate copies it again anyway and never wipes or
     * keeps the array it is given. A throw reads as "not remembered", as a read
     * error does in Rust's `PairedStore::secret`.
     */
    fun secret(senderId: String): ByteArray?

    /**
     * Saves a secret, copying [secret]: the caller wipes its array afterwards.
     * Called only when none is saved for this id. A throw is logged and the
     * sender is still let in, as in Rust.
     */
    fun remember(senderId: String, secret: ByteArray)
}
