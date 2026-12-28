package org.openplay.core.sender

import org.openplay.core.crypto.Pairing

/**
 * The sender's side of `pairing.rs`, as handles. [JniSenderPairing] is the real
 * one (core-crypto's JNI over `crates/core/openplay-crypto-jni`); the unit tests
 * use a fake. The handle rules (one check per handle, free exactly once) are the
 * JNI crate's README, "Rules the handles keep".
 */
interface SenderPairing {
    /** Random hex text from the pairing library; [InstallId] is made from it. */
    fun randomHex(): String

    /** `sender_id_for` (pairing.rs): a different id per receiver, so two receivers cannot link this sender. */
    fun senderIdFor(installId: String, fingerprint: String): String

    // ── Code exchange (`CodeExchange::start(Side::Sender, ..)`, `finish`, `SessionKey`) ──

    /**
     * A new code-exchange handle for the code the person typed and the certificate fingerprint this connection
     * saw.
     */
    fun startSender(typedCode: String, fingerprint: String): Long

    /** This sender's SPAKE2 message: `sender_pub_ecdh`. */
    fun message(handle: Long): String

    /** Takes the receiver's message of the code exchange. */
    fun finish(handle: Long, receiverMessage: String)

    /** `pin_proof`: the sender's proof, made after [finish]. */
    fun makeProof(handle: Long): String

    /** Checks the receiver's `confirm`. Spends the handle's one check. */
    fun checkProof(handle: Long, confirm: String): Boolean

    /** Only after a true [checkProof]. */
    fun rememberedSecret(handle: Long): ByteArray

    // ── Remembered receiver (`auth_proof`, `verify_auth_proof`) ──

    /** A new handle for the remembered-receiver check, from the saved secret. */
    fun authStart(secret: ByteArray, fingerprint: String): Long

    /** This sender's nonce, to send to the receiver. */
    fun authNonce(handle: Long): String

    /** Takes the receiver's nonce. */
    fun authSetPeerNonce(handle: Long, receiverNonce: String)

    /** This sender's proof. */
    fun authProof(handle: Long): String

    /** Checks the receiver's proof. Spends the handle's one check. */
    fun authCheck(handle: Long, proof: String): Boolean

    /** Frees a handle. Exactly once per handle. */
    fun free(handle: Long)
}

/** [SenderPairing] over core-crypto's [Pairing]. [Pairing.load] must have been called. */
class JniSenderPairing : SenderPairing {
    private fun ascii(s: String) = s.toByteArray(Charsets.US_ASCII)

    private fun text(b: ByteArray) = String(b, Charsets.US_ASCII)

    override fun randomHex(): String = text(Pairing.randomHex())

    override fun senderIdFor(installId: String, fingerprint: String): String =
        text(Pairing.senderIdFor(ascii(installId), ascii(fingerprint)))

    override fun startSender(typedCode: String, fingerprint: String): Long {
        val code = ascii(typedCode)
        try {
            return Pairing.startSender(code, ascii(fingerprint))
        } finally {
            code.fill(0)
        }
    }

    override fun message(handle: Long): String = text(Pairing.message(handle))

    override fun finish(handle: Long, receiverMessage: String) = Pairing.finish(handle, ascii(receiverMessage))

    override fun makeProof(handle: Long): String = text(Pairing.makeProof(handle))

    override fun checkProof(handle: Long, confirm: String): Boolean = Pairing.checkProof(handle, ascii(confirm))

    override fun rememberedSecret(handle: Long): ByteArray = Pairing.rememberedSecret(handle)

    override fun authStart(secret: ByteArray, fingerprint: String): Long =
        Pairing.authStart(Pairing.SENDER, secret, ascii(fingerprint))

    override fun authNonce(handle: Long): String = text(Pairing.authNonce(handle))

    override fun authSetPeerNonce(handle: Long, receiverNonce: String) = Pairing.authSetPeerNonce(handle, ascii(receiverNonce))

    override fun authProof(handle: Long): String = text(Pairing.authProof(handle))

    override fun authCheck(handle: Long, proof: String): Boolean = Pairing.authCheck(handle, ascii(proof))

    override fun free(handle: Long) = Pairing.free(handle)
}

/**
 * Receivers this sender needs no code for again, keyed by fingerprint, as the
 * Linux sender's `paired-receivers.json`. The app passes none yet (every share
 * asks for the code); the design note wants these under an Android Keystore key
 * (decision 7), which is not built.
 */
interface RememberedReceivers {
    /** The secret saved for the receiver with this fingerprint, or null. */
    fun secret(fingerprint: String): ByteArray?

    /** Saves the secret for the receiver with this fingerprint. */
    fun remember(fingerprint: String, secret: ByteArray)

    /** Removes what is saved for the receiver with this fingerprint. */
    fun forget(fingerprint: String)
}
