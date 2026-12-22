package org.openplay.core.crypto

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.GateTransport
import org.openplay.core.protocol.PROTOCOL_VERSION
import org.openplay.core.protocol.PairingEngine
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage
import java.io.File
import java.net.InetAddress
import java.nio.file.Path

/** Loads the JNI library named by `-Popenplay.jniLib`, or skips the test. */
internal object Jni {
    fun assumeLoaded() {
        val lib = System.getProperty("openplay.jniLib").orEmpty()
        assumeTrue(lib.isNotEmpty(), "set -Popenplay.jniLib to the built libopenplay_crypto_jni")
        Pairing.load(File(lib).absoluteFile)
    }

    fun ascii(b: ByteArray) = String(b, Charsets.US_ASCII)
}

/**
 * The real `pairing.rs`, through the JNI library, in the receiver's [Gate]. The
 * sender's half is played with the same library's sender handles.
 */
class JniPairingEngineTest {
    @TempDir
    lateinit var dir: Path

    private val fingerprint = "D2:12:7A:0D:3C:42:F6:A7:E6:74:33:4F:B9:3E:2D:A1:69:7E:60:ED:65:E9:07:B0:DA:73:AA:3A:53:CE:58:5C"
    private val fp = fingerprint.toByteArray()
    private val peer = InetAddress.getByName("192.0.2.10")

    @BeforeEach
    fun load() = Jni.assumeLoaded()

    private class Recording : GateTransport {
        val sent = mutableListOf<Pair<ConnectionId, SignalingMessage>>()
        val closed = mutableListOf<ConnectionId>()

        override fun send(connection: ConnectionId, message: SignalingMessage) {
            sent += connection to message
        }

        override fun close(connection: ConnectionId) {
            closed += connection
        }

        fun to(c: ConnectionId) = sent.filter { it.first == c }.map { it.second }
    }

    private fun request(paired: Boolean) = SignalingMessage.SessionRequest(
        senderId = "openplay-0123",
        displayName = "Alice",
        protocolVersion = PROTOCOL_VERSION,
        capabilities = Capabilities(listOf("h264"), emptyList(), null, 30u, true),
        paired = paired,
    )

    /** The sender's answer to a challenge with [code], and its handle to check the confirm. */
    private fun answer(code: String, challenge: SignalingMessage.PairingChallenge): Pair<Long, SignalingMessage.PairingResponse> {
        val h = Pairing.startSender(code.toByteArray(), fp)
        Pairing.finish(h, challenge.receiverPubEcdh.toByteArray())
        return h to SignalingMessage.PairingResponse(Jni.ascii(Pairing.message(h)), Jni.ascii(Pairing.makeProof(h)))
    }

    @Test
    fun `handles keep one guess, and a receiver never proves first`() {
        val e = JniPairingEngine()
        val r = e.startReceiver(fp)
        val code = Jni.ascii(e.code(r))
        assertTrue(code.matches(Regex("[0-9]{6}")))
        assertThrows<RuntimeException> { e.makeProof(r) }.also {
            assertTrue(it.message!!.startsWith("Rust error: openplay pairing error 2 WRONG_STATE"), it.message)
        }
        val wrong = ((code[0] - '0' + 1) % 10).toString() + code.substring(1)
        val s = Pairing.startSender(wrong.toByteArray(), fp)
        Pairing.finish(s, e.message(r))
        e.finish(r, Pairing.message(s))
        assertFalse(e.checkProof(r, Pairing.makeProof(s)))
        val spent = assertThrows<RuntimeException> { e.checkProof(r, Pairing.makeProof(s)) }
        assertTrue(spent.message!!.contains("SPENT"), spent.message)
        assertFalse(code in spent.message!!, "an error never carries the code")
        e.free(r)
        Pairing.free(s)
        assertThrows<RuntimeException> { e.free(r) }
    }

    @Test
    fun `Allow then the right code lets the sender in, and it is remembered, and next time Allow is still asked`() {
        val transport = Recording()
        val store = PairedSendersFile(dir.resolve(PairedSendersFile.FILE_NAME))
        val gate = Gate(GateConfig("Phone"), JniPairingEngine(), store, fingerprint, transport)

        gate.onMessage(1, peer, request(paired = false), viaRelay = false)
        val prompt = gate.status as GateStatus.PendingConsent
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))
        gate.decide(1, prompt.prompt, accept = true, remember = true)
        val shown = gate.status as GateStatus.ShowingCode
        val (s, response) = answer(shown.code, transport.to(1).single() as SignalingMessage.PairingChallenge)
        gate.onMessage(1, peer, response, viaRelay = false)
        val (confirm, accept) = transport.to(1).drop(1)
        assertTrue(Pairing.checkProof(s, (confirm as SignalingMessage.PairingConfirm).confirm.toByteArray()))
        assertTrue(accept is SignalingMessage.SessionAccept)
        val senderSecret = Pairing.rememberedSecret(s)
        Pairing.free(s)
        assertArrayEquals(senderSecret, store.secret("openplay-0123"), "both ends remember the same secret")
        gate.connectionClosed(1)

        // Remembered: the prompt again, nothing sent before Allow, then no code.
        gate.onMessage(2, peer, request(paired = true), viaRelay = false)
        val again = gate.status as GateStatus.PendingConsent
        assertEquals(emptyList<SignalingMessage>(), transport.to(2))
        gate.decide(2, again.prompt, accept = true, remember = false)
        assertEquals(GateStatus.Waiting, gate.status, "no code is shown to a remembered sender")
        val challenge = transport.to(2).single() as SignalingMessage.AuthChallenge
        val a = Pairing.authStart(PairingEngine.SENDER, senderSecret, fp)
        Pairing.authSetPeerNonce(a, challenge.nonce.toByteArray())
        gate.onMessage(2, peer, SignalingMessage.AuthResponse(Jni.ascii(Pairing.authNonce(a)), Jni.ascii(Pairing.authProof(a))), viaRelay = false)
        val (authConfirm, accept2) = transport.to(2).drop(1)
        assertTrue(Pairing.authCheck(a, (authConfirm as SignalingMessage.AuthConfirm).proof.toByteArray()))
        assertTrue(accept2 is SignalingMessage.SessionAccept)
        Pairing.free(a)
        assertTrue(gate.isAdmitted(2))
    }

    @Test
    fun `a wrong code is refused and a second answer on the same Allow is not looked at`() {
        val transport = Recording()
        val gate = Gate(GateConfig("Phone"), JniPairingEngine(), PairedSendersFile(dir.resolve("p.json")), fingerprint, transport)
        gate.onMessage(1, peer, request(paired = false), viaRelay = false)
        gate.decide(1, (gate.status as GateStatus.PendingConsent).prompt, accept = true, remember = false)
        val code = (gate.status as GateStatus.ShowingCode).code
        val challenge = transport.to(1).single() as SignalingMessage.PairingChallenge
        val wrong = ((code[0] - '0' + 1) % 10).toString() + code.substring(1)
        val (s1, bad) = answer(wrong, challenge)
        val (s2, good) = answer(code, challenge)
        gate.onMessage(1, peer, bad, viaRelay = false)
        gate.onMessage(1, peer, good, viaRelay = false)
        assertEquals(listOf(SignalingMessage.SessionReject(RejectReason.WRONG_CODE)), transport.to(1).drop(1))
        assertEquals(listOf(1L), transport.closed)
        assertFalse(gate.isAdmitted(1))
        assertEquals(GateStatus.Waiting, gate.status)
        Pairing.free(s1)
        Pairing.free(s2)
    }
}
