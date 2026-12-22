package org.openplay.core.crypto

import org.openplay.core.protocol.PairingEngine

/**
 * The gate's [PairingEngine] over the real `pairing.rs`, through [Pairing]. Every
 * rule (one guess per handle, the receiver's code made inside its handle, the
 * receiver proving second) is kept by the Rust handles; this class adds none
 * and removes none.
 *
 * [Pairing.load] must have run first; constructing one before that fails, so a
 * missing library is found at start-up rather than at the first Allow.
 */
class JniPairingEngine : PairingEngine {
    init {
        check(Pairing.isLoaded) { "load the JNI library with Pairing.load first" }
    }

    override fun startReceiver(ownFingerprint: ByteArray): Long = Pairing.startReceiver(ownFingerprint)

    override fun code(handle: Long): ByteArray = Pairing.code(handle)

    override fun message(handle: Long): ByteArray = Pairing.message(handle)

    override fun finish(handle: Long, peerMessage: ByteArray) = Pairing.finish(handle, peerMessage)

    override fun checkProof(handle: Long, proof: ByteArray): Boolean = Pairing.checkProof(handle, proof)

    override fun makeProof(handle: Long): ByteArray = Pairing.makeProof(handle)

    override fun rememberedSecret(handle: Long): ByteArray = Pairing.rememberedSecret(handle)

    override fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray): Long =
        Pairing.authStart(side, secret, receiverFingerprint)

    override fun authNonce(handle: Long): ByteArray = Pairing.authNonce(handle)

    override fun authSetPeerNonce(handle: Long, peerNonce: ByteArray) = Pairing.authSetPeerNonce(handle, peerNonce)

    override fun authProof(handle: Long): ByteArray = Pairing.authProof(handle)

    override fun authCheck(handle: Long, proof: ByteArray): Boolean = Pairing.authCheck(handle, proof)

    override fun free(handle: Long) = Pairing.free(handle)
}
