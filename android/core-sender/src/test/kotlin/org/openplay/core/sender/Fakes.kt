package org.openplay.core.sender

import org.openplay.core.protocol.NegotiatedParams
import org.openplay.core.protocol.SignalingMessage
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * A stand-in for pairing.rs with the JNI handles' rules (one check per handle,
 * free exactly once) and proofs anyone can work out: enough to drive the
 * handshake's states. The real maths is in RustReceiverInteropTest.
 */
class FakePairing : SenderPairing {
    private class Handle(val code: String?, val secret: String?, val fp: String) {
        var peer: String? = null
        var nonce = "n${System.nanoTime()}"
        var checked = false
        var passed = false
    }

    private val handles = HashMap<Long, Handle>()
    private var next = 1L
    val freed = mutableListOf<Long>()

    val open: Int get() = handles.size

    override fun randomHex() = "0123456789abcdef0123456789abcdef0123456789abcdef"

    override fun senderIdFor(installId: String, fingerprint: String) = "id-$installId-${Fingerprint.normalise(fingerprint).take(8)}"

    private fun h(handle: Long) = handles[handle] ?: throw RuntimeException("Rust error: openplay pairing error 1 UNKNOWN_HANDLE")

    override fun startSender(typedCode: String, fingerprint: String): Long {
        if (typedCode.length != 6 || !typedCode.all { it.isDigit() }) throw RuntimeException("Rust error: openplay pairing error 2 BAD_CODE")
        return (next++).also { handles[it] = Handle(typedCode, null, fingerprint) }
    }

    override fun message(handle: Long) = "spake-sender"

    override fun finish(handle: Long, receiverMessage: String) {
        if (!receiverMessage.startsWith("spake-receiver")) throw RuntimeException("Rust error: openplay pairing error 3 BAD_MESSAGE")
        h(handle).peer = receiverMessage
    }

    override fun makeProof(handle: Long) = with(h(handle)) { proof("sender", code!!, fp) }

    override fun checkProof(handle: Long, confirm: String): Boolean = with(h(handle)) {
        if (checked) throw RuntimeException("Rust error: openplay pairing error 4 SPENT")
        checked = true
        passed = confirm == proof("receiver", code!!, fp)
        passed
    }

    override fun rememberedSecret(handle: Long): ByteArray = with(h(handle)) {
        check(passed) { "WRONG_STATE" }
        "secret-$code".toByteArray()
    }

    override fun authStart(secret: ByteArray, fingerprint: String): Long =
        (next++).also { handles[it] = Handle(null, String(secret), fingerprint) }

    override fun authNonce(handle: Long) = h(handle).nonce

    override fun authSetPeerNonce(handle: Long, receiverNonce: String) {
        h(handle).peer = receiverNonce
    }

    override fun authProof(handle: Long) = with(h(handle)) { "auth-sender:$secret:$peer:$nonce" }

    override fun authCheck(handle: Long, proof: String): Boolean = with(h(handle)) {
        if (checked) throw RuntimeException("Rust error: openplay pairing error 4 SPENT")
        checked = true
        proof == "auth-receiver:$secret:$peer:$nonce"
    }

    override fun free(handle: Long) {
        handles.remove(handle) ?: throw RuntimeException("Rust error: openplay pairing error 1 UNKNOWN_HANDLE")
        freed += handle
    }

    companion object {
        fun proof(side: String, code: String, fp: String) = "$side-proof:$code:$fp:spake-receiver"
    }
}

/** A link whose replies a test queues, recording what the sender sent. */
class FakeLink : SignalingLink {
    val replies = LinkedBlockingQueue<SignalingConnection.Incoming>()
    val sent = LinkedBlockingQueue<SignalingMessage>()

    fun reply(vararg messages: SignalingMessage) = messages.forEach { replies.put(SignalingConnection.Incoming.Message(it)) }

    fun close() = replies.put(SignalingConnection.Incoming.Closed)

    override fun send(message: SignalingMessage): Boolean {
        sent.put(message)
        return true
    }

    override fun poll(timeoutMs: Long) = replies.poll(timeoutMs, TimeUnit.MILLISECONDS)
}

class FakeControl(var code: String? = null) : ShareControl {
    @Volatile var stopped = false

    @Volatile var wantsCode = false
    val statuses = mutableListOf<String>()

    override fun isStopped() = stopped

    override fun requestCode() {
        wantsCode = true
    }

    override fun takeCode(): String? = if (wantsCode) code.also { code = null } else null

    override fun status(text: String) {
        statuses += text
    }
}

class MemoryReceivers : RememberedReceivers {
    val map = HashMap<String, ByteArray>()

    override fun secret(fingerprint: String) = map[Fingerprint.normalise(fingerprint)]?.copyOf()

    override fun remember(fingerprint: String, secret: ByteArray) {
        map[Fingerprint.normalise(fingerprint)] = secret.copyOf()
    }

    override fun forget(fingerprint: String) {
        map.remove(Fingerprint.normalise(fingerprint))
    }
}

fun accept() = SignalingMessage.SessionAccept("receiver", NegotiatedParams("h264", null, 8000u, 30u), dataChannels = true)
