package org.openplay.core.protocol

/**
 * A stand-in for the JNI `PairingEngine` that keeps the handle rules of
 * `openplay-crypto-jni`'s README ("Rules the handles keep"): one check per
 * handle, a receiver proves only after the sender's proof checked out, every
 * handle freed exactly once. It does no cryptography: a "proof" is a string
 * that only a sender who knows the code (or the secret and both nonces) can
 * build, which is enough to drive the gate.
 *
 * [failOn] makes a method throw, by name, to test the gate's failure paths.
 */
class FakePairingEngine(private val codes: Iterator<String> = generateSequence(100_000) { it + 1 }.map { it.toString() }.iterator()) :
    PairingEngine {
    private class Code(val code: String, var finished: Boolean = false, var checked: Boolean = false, var passed: Boolean = false)

    private class Auth(val secret: String, val nonce: String, var peerNonce: String? = null, var checked: Boolean = false, var passed: Boolean = false)

    private var next = 1L
    private val codesByHandle = HashMap<Long, Code>()
    private val auths = HashMap<Long, Auth>()

    /** Method name to the throwable it throws (once per call, every call). */
    val failOn = HashMap<String, Throwable>()

    /** Handles not yet freed. The gate must leave none behind. */
    val live: Set<Long> get() = codesByHandle.keys + auths.keys

    /** Every code this engine has handed out, in order. */
    val issuedCodes = mutableListOf<String>()

    private fun trip(method: String) {
        failOn[method]?.let { throw it }
    }

    private fun exchange(h: Long) = codesByHandle[h] ?: throw RuntimeException("UNKNOWN_HANDLE")

    private fun auth(h: Long) = auths[h] ?: throw RuntimeException("UNKNOWN_HANDLE")

    override fun startReceiver(ownFingerprint: ByteArray): Long {
        trip("startReceiver")
        val c = codes.next()
        issuedCodes += c
        return next++.also { codesByHandle[it] = Code(c) }
    }

    override fun code(handle: Long): ByteArray {
        trip("code")
        val c = exchange(handle)
        if (c.checked) throw RuntimeException("WRONG_STATE")
        return c.code.toByteArray()
    }

    override fun message(handle: Long): ByteArray {
        trip("message")
        exchange(handle)
        return "42${"ab".repeat(32)}".toByteArray()
    }

    override fun finish(handle: Long, peerMessage: ByteArray) {
        trip("finish")
        val c = exchange(handle)
        if (c.finished || c.checked) throw RuntimeException("WRONG_STATE")
        c.finished = true
        if (!String(peerMessage).startsWith("41")) {
            c.checked = true // a failed finish spends the handle
            throw RuntimeException("BAD_PEER_MESSAGE")
        }
    }

    override fun checkProof(handle: Long, proof: ByteArray): Boolean {
        trip("checkProof")
        val c = exchange(handle)
        if (c.checked || !c.finished) throw RuntimeException("SPENT")
        c.checked = true
        c.passed = String(proof) == senderProof(c.code)
        return c.passed
    }

    override fun makeProof(handle: Long): ByteArray {
        trip("makeProof")
        val c = exchange(handle)
        if (!c.passed) throw RuntimeException("WRONG_STATE")
        return "confirm:${c.code}".toByteArray()
    }

    override fun rememberedSecret(handle: Long): ByteArray {
        trip("rememberedSecret")
        val c = exchange(handle)
        if (!c.passed) throw RuntimeException("WRONG_STATE")
        return secretFor(c.code).toByteArray()
    }

    override fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray): Long {
        trip("authStart")
        require(side == PairingEngine.RECEIVER)
        val h = next++
        auths[h] = Auth(String(secret), "rn$h")
        return h
    }

    override fun authNonce(handle: Long): ByteArray {
        trip("authNonce")
        return auth(handle).nonce.toByteArray()
    }

    override fun authSetPeerNonce(handle: Long, peerNonce: ByteArray) {
        trip("authSetPeerNonce")
        val a = auth(handle)
        if (a.peerNonce != null) throw RuntimeException("WRONG_STATE")
        a.peerNonce = String(peerNonce)
    }

    override fun authProof(handle: Long): ByteArray {
        trip("authProof")
        val a = auth(handle)
        if (!a.passed) throw RuntimeException("WRONG_STATE")
        return "receiver:${a.secret}:${a.nonce}:${a.peerNonce}".toByteArray()
    }

    override fun authCheck(handle: Long, proof: ByteArray): Boolean {
        trip("authCheck")
        val a = auth(handle)
        if (a.checked || a.peerNonce == null) throw RuntimeException("SPENT")
        a.checked = true
        a.passed = String(proof) == senderAuthProof(a.secret, a.nonce, a.peerNonce!!)
        return a.passed
    }

    override fun free(handle: Long) {
        if (codesByHandle.remove(handle) == null && auths.remove(handle) == null) throw RuntimeException("UNKNOWN_HANDLE")
    }

    companion object {
        /** What a sender that typed [code] sends as `pin_proof`. */
        fun senderProof(code: String) = "pin:$code"

        fun secretFor(code: String) = "secret-of-$code"

        /** What a sender holding [secret] sends as `proof` for these nonces. */
        fun senderAuthProof(secret: String, receiverNonce: String, senderNonce: String) = "sender:$secret:$receiverNonce:$senderNonce"
    }
}

/** A store that hands out copies, as [RememberedSenders] asks. [failSecret] / [failRemember] make it throw. */
class MemoryRemembered : RememberedSenders {
    val secrets = HashMap<String, String>()
    var failSecret: Throwable? = null
    var failRemember: Throwable? = null

    override fun secret(senderId: String): ByteArray? {
        failSecret?.let { throw it }
        return secrets[senderId]?.toByteArray()
    }

    override fun remember(senderId: String, secret: ByteArray) {
        failRemember?.let { throw it }
        secrets[senderId] = String(secret)
    }
}

/** A careless store that hands out and keeps the very arrays: the gate must never wipe them. */
class ReferenceKeepingRemembered : RememberedSenders {
    val arrays = HashMap<String, ByteArray>()

    override fun secret(senderId: String): ByteArray? = arrays[senderId]

    override fun remember(senderId: String, secret: ByteArray) {
        arrays[senderId] = secret
    }
}

class RecordingTransport : GateTransport {
    val sent = mutableListOf<Pair<ConnectionId, SignalingMessage>>()
    val closed = mutableListOf<ConnectionId>()

    /** Return a throwable to make that send throw instead of recording it. */
    var failSend: (SignalingMessage) -> Throwable? = { null }

    override fun send(connection: ConnectionId, message: SignalingMessage) {
        failSend(message)?.let { throw it }
        sent += connection to message
    }

    override fun close(connection: ConnectionId) {
        closed += connection
    }

    fun to(connection: ConnectionId): List<SignalingMessage> = sent.filter { it.first == connection }.map { it.second }

    fun clear() {
        sent.clear()
        closed.clear()
    }
}
