package org.openplay.core.protocol

import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import java.net.InetAddress

/**
 * The receiver gate (a port of crates/apps/openplay-receiver/src/net/gate.rs)
 * against a fake [PairingEngine]. The real SPAKE2 is checked by the JNI crate's
 * own tests; these check the rules around it.
 */
class GateTest {
    private val transport = RecordingTransport()
    private val engine = FakePairingEngine()
    private val remembered = MemoryRemembered()
    private val failures = mutableListOf<Throwable>()
    private var now = 1_000_000L
    private val fingerprint = "a1".repeat(32)

    private fun gate(config: GateConfig = GateConfig("Meeting Room"), store: RememberedSenders = remembered) =
        Gate(config, engine, store, fingerprint, transport, { now }, { failures += it })

    private val alice = InetAddress.getByName("192.0.2.10")
    private val bob = InetAddress.getByName("192.0.2.20")

    private fun request(name: String = "Alice", senderId: String = "openplay-alice", paired: Boolean = false, audio: Boolean = false) =
        SignalingMessage.SessionRequest(
            senderId = senderId,
            displayName = name,
            protocolVersion = PROTOCOL_VERSION,
            capabilities = Capabilities(listOf("h264"), if (audio) listOf("opus") else emptyList(), null, 60u, true),
            paired = paired,
        )

    private fun right(code: String) = SignalingMessage.PairingResponse("41cd", FakePairingEngine.senderProof(code))

    private fun reject(reason: RejectReason) = SignalingMessage.SessionReject(reason)

    /** The refusal for a source that has to wait, with the seconds left. */
    private fun wait(secs: Int) = SignalingMessage.SessionReject(RejectReason.BUSY, secs.toUInt())

    private fun consent(g: Gate) = g.status as GateStatus.PendingConsent

    private fun shown(g: Gate) = g.status as GateStatus.ShowingCode

    /** Presses Allow on the prompt on screen, which must be [connection]'s. */
    private fun allow(g: Gate, connection: ConnectionId, remember: Boolean = false) {
        val s = consent(g)
        assertEquals(connection, s.connection)
        g.decide(connection, s.prompt, accept = true, remember = remember)
    }

    /** Presses Deny on whatever question is on screen. */
    private fun deny(g: Gate) {
        when (val s = g.status) {
            is GateStatus.PendingConsent -> g.decide(s.connection, s.prompt, accept = false, remember = false)
            is GateStatus.ShowingCode -> g.decide(s.connection, s.prompt, accept = false, remember = false)
            GateStatus.Waiting -> error("nothing on screen")
        }
    }

    private fun assertClean(g: Gate) {
        assertEquals(GateStatus.Waiting, g.status)
        assertEquals(emptySet<Long>(), engine.live, "every handle is freed")
    }

    @Test
    fun `the status on screen never prints the code`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        val shown = shown(g)
        assertEquals(6, shown.code.length)
        assertFalse(shown.code in shown.toString(), "toString gives the code away")
        assertTrue("Alice" in shown.toString())
    }

    @Test
    fun `a files-only request is refused before any prompt, even if it names h264`() {
        val g = gate()
        val named = request().copy(filesOnly = true)
        val unnamed = named.copy(capabilities = named.capabilities.copy(videoCodecs = emptyList()))
        listOf(named, unnamed, named.copy(paired = true)).forEachIndexed { i, r ->
            val connection = i + 1L
            g.onMessage(connection, alice, r, viaRelay = false)
            assertEquals(GateStatus.Waiting, g.status, "nobody is asked")
            assertEquals(listOf(reject(RejectReason.NO_COMPATIBLE_CODECS)), transport.to(connection))
        }
        assertClean(g)

        // It spends no prompt and starts no cool-down: a cast can still be asked for.
        g.onMessage(1, alice, request(), viaRelay = false)
        assertEquals(1L, consent(g).connection)
    }

    @Test
    fun `the right code after Allow lets the sender in, confirm before accept`() {
        val g = gate()
        g.onMessage(1, alice, request(audio = true), viaRelay = false)
        assertEquals("Alice", consent(g).senderName)
        assertEquals(emptyList<SignalingMessage>(), transport.to(1), "nothing is sent before Allow")

        allow(g, 1)
        val code = shown(g).code
        assertTrue(transport.to(1).single() is SignalingMessage.PairingChallenge)

        g.onMessage(1, alice, right(code), viaRelay = false)
        val sent = transport.to(1)
        assertEquals(SignalingMessage.PairingConfirm("confirm:$code", fingerprint), sent[1])
        assertEquals(
            SignalingMessage.SessionAccept("Meeting Room", NegotiatedParams("h264", "opus", 6000u, 30u), false),
            sent[2],
        )
        assertTrue(g.isAdmitted(1))
        assertClean(g)
    }

    @Test
    fun `the accept carries this device's screen and the most it has a use for`() {
        val g = Gate(GateConfig("Tablet"), engine, remembered, fingerprint, transport, { now }, screen = { Resolution(1280u, 800u) })
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        assertFalse(transport.to(1).any { it is SignalingMessage.SessionAccept }, "nothing about the screen before the code")
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        assertEquals(
            SignalingMessage.SessionAccept("Tablet", NegotiatedParams("h264", null, 4096u, 30u, Resolution(1280u, 800u)), false),
            transport.to(1).last(),
        )
    }

    @Test
    fun `a wrong code is refused, closes, and spends the one guess`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        val code = shown(g).code

        g.onMessage(1, alice, right("999999"), viaRelay = false)
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(1).last())
        assertEquals(listOf(1L), transport.closed)
        assertFalse(g.isAdmitted(1))
        assertClean(g)

        // A second guess on the same Allow, even the right one, is not looked at.
        transport.clear()
        g.onMessage(1, alice, right(code), viaRelay = false)
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))
        assertFalse(g.isAdmitted(1))
    }

    @Test
    fun `a broken SPAKE2 message reads as a wrong code`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        g.onMessage(1, alice, SignalingMessage.PairingResponse("zz", FakePairingEngine.senderProof(shown(g).code)), viaRelay = false)
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(1).last())
        assertFalse(g.isAdmitted(1))
        assertClean(g)
    }

    @Test
    fun `after a refusal the source waits, then gets a new Allow and a new code`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        val first = shown(g).code
        g.onMessage(1, alice, right("000000"), viaRelay = false)

        transport.clear()
        g.onMessage(2, alice, request(), viaRelay = false)
        assertEquals(listOf(wait(10)), transport.to(2), "no prompt during the cool-down, and the wait is told")
        assertEquals(listOf(2L), transport.closed)
        assertEquals(GateStatus.Waiting, g.status)

        now += 10_000
        g.onMessage(3, alice, request(), viaRelay = false)
        assertEquals(3L, consent(g).connection, "Allow is asked again")
        allow(g, 3)
        val second = shown(g).code
        assertTrue(first != second, "each Allow has its own code")
        g.onMessage(3, alice, right(first), viaRelay = false) // the old code is worth nothing now
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(3).last())
    }

    /** gate.rs `a_try_during_the_wait_is_told_how_long_and_gets_no_prompt`. */
    @Test
    fun `a try during the wait is told the seconds left, rounded up, and gets no prompt`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        deny(g)
        var connection = 2L
        // Of 10 s: all of it, 9.2 s told as 10, 9 s as 9, 1 ms as 1.
        for ((passedMs, told) in listOf(0L to 10, 800L to 10, 200L to 9, 8_999L to 1)) {
            now += passedMs
            g.onMessage(connection, alice, request(), viaRelay = false)
            assertEquals(listOf(wait(told)), transport.to(connection))
            assertEquals(GateStatus.Waiting, g.status, "no prompt may appear")
            connection++
        }
        // Another address is told nothing of it: it gets its prompt.
        g.onMessage(connection, bob, request("Bob", "openplay-bob"), viaRelay = false)
        assertEquals(connection, consent(g).connection)
        deny(g)
        // Asking did not make the wait longer or shorter: it is over 1 ms later.
        now += 1
        connection++
        g.onMessage(connection, alice, request(), viaRelay = false)
        assertEquals(connection, consent(g).connection)
    }

    @Test
    fun `the cool-down doubles up to 120 s`() {
        val g = gate()
        var connection = 1L
        for (delaySeconds in listOf(10, 20, 40, 80, 120, 120)) {
            g.onMessage(connection, alice, request(), viaRelay = false)
            deny(g)
            connection++
            now += delaySeconds * 1000L - 1
            g.onMessage(connection, alice, request(), viaRelay = false)
            assertEquals(wait(1), transport.to(connection).single(), "still waiting at ${delaySeconds}s - 1 ms: 1 ms is told as 1 s")
            connection++
            now += 1
        }
        g.onMessage(connection, alice, request(), viaRelay = false)
        assertEquals(connection, consent(g).connection)
    }

    @Test
    fun `a cool-down is forgotten after 10 quiet minutes`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        deny(g)
        now += 600_000
        g.onMessage(2, alice, request(), viaRelay = false)
        deny(g) // a first refusal again: 10 s, not 20 s
        now += 10_000
        g.onMessage(3, alice, request(), viaRelay = false)
        assertEquals(3L, consent(g).connection)
    }

    @Test
    fun `the cool-down table keeps 64 entries and drops the one expiring first`() {
        val g = gate()
        val peers = (1..65).map { InetAddress.getByName("10.0.0.$it") }
        peers.forEachIndexed { i, peer ->
            g.onMessage(i + 1L, peer, request(), viaRelay = false)
            deny(g)
            now += 1
        }
        transport.clear()
        g.onMessage(100, peers[1], request(), viaRelay = false)
        assertEquals(listOf(wait(10)), transport.to(100))
        assertEquals(listOf(100L), transport.closed, "the second-oldest is still cooling down")
        g.onMessage(101, peers[0], request(), viaRelay = false)
        assertEquals(101L, consent(g).connection, "the oldest was dropped to make room")
    }

    @Test
    fun `a second sender gets busy and cannot touch the first prompt`() {
        val g = gate()
        g.onMessage(1, alice, request("Alice"), viaRelay = false)
        val prompt = consent(g)
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(2))
        assertEquals(emptyList<Long>(), transport.closed, "busy for a prompt does not close")

        // Bob's answers and his SessionEnd do nothing to Alice's request.
        g.decide(2, prompt.prompt, accept = true, remember = false)
        g.onMessage(2, bob, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertEquals(prompt, g.status)

        // Also busy while a code is on screen, and while the one screen is in use.
        allow(g, 1)
        g.onMessage(3, bob, request("Bob", "openplay-bob"), viaRelay = false)
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(3))
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(1))
        g.onMessage(4, bob, request("Bob", "openplay-bob"), viaRelay = false)
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(4))
        assertFalse(g.isAdmitted(4))
    }

    @Test
    fun `a late tap after a connection id is reused admits nobody`() {
        val g = gate()
        g.onMessage(7, alice, request("Alice"), viaRelay = false)
        val alicePrompt = consent(g).prompt
        g.connectionClosed(7)

        // The server hands id 7 to Mallory, whose prompt is now up.
        g.onMessage(7, bob, request("Mallory", "openplay-mallory"), viaRelay = false)
        val mallory = consent(g)
        g.decide(7, alicePrompt, accept = true, remember = false) // the tap meant for Alice
        assertEquals(mallory, g.status)
        assertEquals(emptyList<SignalingMessage>(), transport.to(7), "no challenge, no code")

        // Same for the code: an Allow or Deny meant for the prompt cannot answer the code.
        allow(g, 7)
        val code = shown(g)
        g.decide(7, mallory.prompt, accept = false, remember = false)
        g.decide(7, code.prompt, accept = true, remember = false)
        assertEquals(code, g.status)
        assertFalse(g.isAdmitted(7))
        assertTrue(alicePrompt != mallory.prompt && mallory.prompt != code.prompt, "every question has its own id")
    }

    @Test
    fun `a repeated request on the same connection cannot change the name on the prompt`() {
        val g = gate()
        g.onMessage(1, alice, request("Alice"), viaRelay = false)
        val prompt = g.status
        g.onMessage(1, alice, request("Mallory"), viaRelay = false)
        assertEquals(prompt, g.status)
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))
    }

    @Test
    fun `answers nobody asked for are ignored and never accept`() {
        val g = gate()
        val forged = listOf(
            right("100000"),
            SignalingMessage.AuthResponse("5e", "proof"),
            SignalingMessage.SessionAccept("x", NegotiatedParams("h264", null, 1u, 1u)),
            SignalingMessage.PairingConfirm("02", fingerprint),
            SignalingMessage.AuthConfirm("08"),
        )
        forged.forEach { g.onMessage(1, alice, it, viaRelay = false) }
        g.onMessage(1, alice, request(), viaRelay = false)
        val prompt = g.status
        forged.forEach { g.onMessage(1, alice, it, viaRelay = false) }
        assertEquals(prompt, g.status)
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))

        // Allow alone does not let anyone in, and no amount of waiting does.
        allow(g, 1)
        now += 365L * 24 * 3600 * 1000
        g.onMessage(1, alice, SignalingMessage.AuthResponse("5e", "proof"), viaRelay = false) // wrong kind of answer
        assertFalse(g.isAdmitted(1))
        assertTrue(g.status is GateStatus.ShowingCode, "the code is still waiting for its one guess")
        assertTrue(transport.to(1).none { it is SignalingMessage.SessionAccept })
    }

    @Test
    fun `an accepted proof cannot be replayed on a later Allow`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        val captured = right(shown(g).code)
        g.onMessage(1, alice, captured, viaRelay = false)
        assertTrue(g.isAdmitted(1))
        g.endSession(1)

        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        allow(g, 2)
        g.onMessage(2, bob, captured, viaRelay = false)
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(2).last())
        assertFalse(g.isAdmitted(2))
    }

    @Test
    fun `a remembered sender still needs Allow, then its proof`() {
        remembered.secrets["openplay-alice"] = "s3cret"
        val g = gate()
        g.onMessage(1, alice, request(paired = true), viaRelay = false)
        assertEquals(1L, consent(g).connection, "remembered devices skip the code, never Allow")
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))

        allow(g, 1)
        val challenge = transport.to(1).single() as SignalingMessage.AuthChallenge
        assertEquals(GateStatus.Waiting, g.status)
        val senderNonce = "5e5e"
        g.onMessage(
            1,
            alice,
            SignalingMessage.AuthResponse(senderNonce, FakePairingEngine.senderAuthProof("s3cret", challenge.nonce, senderNonce)),
            viaRelay = false,
        )
        val sent = transport.to(1)
        assertEquals(SignalingMessage.AuthConfirm("receiver:s3cret:${challenge.nonce}:$senderNonce"), sent[1])
        assertTrue(sent[2] is SignalingMessage.SessionAccept)
        assertTrue(g.isAdmitted(1))
        assertClean(g)
    }

    @Test
    fun `a wrong or replayed remembered proof is not_paired`() {
        remembered.secrets["openplay-alice"] = "s3cret"
        val g = gate()
        g.onMessage(1, alice, request(paired = true), viaRelay = false)
        allow(g, 1)
        val nonce = (transport.to(1).single() as SignalingMessage.AuthChallenge).nonce
        val good = SignalingMessage.AuthResponse("5e", FakePairingEngine.senderAuthProof("s3cret", nonce, "5e"))
        g.onMessage(1, alice, good, viaRelay = false)
        assertTrue(g.isAdmitted(1))
        g.endSession(1)

        g.onMessage(2, alice, request(paired = true), viaRelay = false)
        allow(g, 2)
        g.onMessage(2, alice, good, viaRelay = false) // the same answer against a new nonce
        assertEquals(reject(RejectReason.NOT_PAIRED), transport.to(2).last())
        assertFalse(g.isAdmitted(2))
        assertClean(g)
    }

    @Test
    fun `paired without a saved secret is asked for the code`() {
        val g = gate()
        g.onMessage(1, alice, request(paired = true), viaRelay = false)
        allow(g, 1)
        assertTrue(transport.to(1).single() is SignalingMessage.PairingChallenge)
        assertTrue(g.status is GateStatus.ShowingCode)
    }

    @Test
    fun `remember saves the secret once and never replaces a saved one`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1, remember = true)
        val code = shown(g).code
        g.onMessage(1, alice, right(code), viaRelay = false)
        assertEquals(FakePairingEngine.secretFor(code), remembered.secrets["openplay-alice"])
        g.endSession(1)

        g.onMessage(2, bob, request("Bob", senderId = "openplay-alice"), viaRelay = false) // another device, same id
        allow(g, 2, remember = true)
        g.onMessage(2, bob, right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(2))
        assertEquals(FakePairingEngine.secretFor(code), remembered.secrets["openplay-alice"], "the saved entry stays")
    }

    @Test
    fun `the gate never wipes an array the store owns`() {
        val store = ReferenceKeepingRemembered()
        val g = gate(GateConfig("Room", maxScreens = 2), store)
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1, remember = true)
        val code = shown(g).code
        g.onMessage(1, alice, right(code), viaRelay = false)
        val kept = store.arrays.getValue("openplay-alice")
        assertArrayEquals(FakePairingEngine.secretFor(code).toByteArray(), kept, "remember() got a copy")

        // The store hands out its own array; the challenge path must not wipe it.
        g.onMessage(2, alice, request(paired = true), viaRelay = false)
        allow(g, 2)
        assertTrue(transport.to(2).single() is SignalingMessage.AuthChallenge)
        assertArrayEquals(FakePairingEngine.secretFor(code).toByteArray(), store.arrays.getValue("openplay-alice"))
    }

    @Test
    fun `a store that cannot be read means the code, as in Rust`() {
        remembered.secrets["openplay-alice"] = "s3cret"
        remembered.failSecret = IllegalStateException("disk")
        val g = gate()
        g.onMessage(1, alice, request(paired = true), viaRelay = false)
        allow(g, 1)
        assertTrue(transport.to(1).single() is SignalingMessage.PairingChallenge)
        assertTrue(failures.single() is IllegalStateException)
    }

    @Test
    fun `remembering is best effort and never strands a cast`() {
        val g = gate(GateConfig("Room", maxScreens = 3))
        // The store throws when read after the code was right.
        remembered.failSecret = IllegalStateException("read")
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1, remember = true)
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(1), "a right code is let in, as Rust does when remembering fails")
        assertTrue(remembered.secrets.isEmpty())

        // The store throws when written.
        remembered.failSecret = null
        remembered.failRemember = IllegalStateException("write")
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        allow(g, 2, remember = true)
        g.onMessage(2, bob, right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(2))

        // The engine cannot give the secret.
        remembered.failRemember = null
        engine.failOn["rememberedSecret"] = RuntimeException("SPENT")
        g.onMessage(3, InetAddress.getByName("192.0.2.30"), request("Carol", "openplay-carol"), viaRelay = false)
        allow(g, 3, remember = true)
        g.onMessage(3, InetAddress.getByName("192.0.2.30"), right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(3), "Rust's remembered_secret cannot fail; Kotlin lets the right code in without remembering")
        assertTrue(remembered.secrets.isEmpty())
        assertClean(g)
        assertEquals(3, failures.size)
    }

    @Test
    fun `an engine failure during Allow refuses cleanly`() {
        for (method in listOf("startReceiver", "code", "message")) {
            val g = gate()
            engine.failOn.clear()
            engine.failOn[method] = RuntimeException(method)
            transport.clear()
            g.onMessage(1, alice, request(), viaRelay = false)
            allow(g, 1)
            assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(1), method)
            assertEquals(listOf(1L), transport.closed, method)
            assertFalse(g.isAdmitted(1))
            assertClean(g)
            g.onMessage(2, alice, request(), viaRelay = false)
            assertEquals(wait(10), transport.to(2).single(), "$method: the cool-down started")
        }
        remembered.secrets["openplay-alice"] = "s3cret"
        for (method in listOf("authStart", "authNonce")) {
            val g = gate()
            engine.failOn.clear()
            engine.failOn[method] = RuntimeException(method)
            transport.clear()
            g.onMessage(1, alice, request(paired = true), viaRelay = false)
            allow(g, 1)
            assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(1), method)
            assertClean(g)
        }
    }

    @Test
    fun `an Error during Allow still refuses cleanly, then propagates`() {
        val g = gate()
        engine.failOn["message"] = OutOfMemoryError("test")
        g.onMessage(1, alice, request(), viaRelay = false)
        val prompt = consent(g).prompt
        assertThrows<OutOfMemoryError> { g.decide(1, prompt, accept = true, remember = false) }
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(1))
        assertEquals(listOf(1L), transport.closed)
        assertClean(g)
    }

    @Test
    fun `a transport failure while sending the challenge frees the handle and refuses`() {
        val g = gate()
        transport.failSend = { if (it is SignalingMessage.PairingChallenge) IllegalStateException("socket") else null }
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(1))
        assertClean(g)
    }

    @Test
    fun `engine failures while checking an answer are failed proofs`() {
        val g = gate(GateConfig("Room", maxScreens = 5))
        var connection = 1L
        for (method in listOf("finish", "checkProof", "makeProof")) {
            engine.failOn.clear()
            g.onMessage(connection, InetAddress.getByName("10.1.0.$connection"), request(), viaRelay = false)
            allow(g, connection)
            val code = shown(g).code
            engine.failOn[method] = RuntimeException(method)
            g.onMessage(connection, InetAddress.getByName("10.1.0.$connection"), right(code), viaRelay = false)
            assertEquals(reject(RejectReason.WRONG_CODE), transport.to(connection).last(), method)
            assertFalse(g.isAdmitted(connection), method)
            assertClean(g)
            connection++
        }
        engine.failOn.clear()
        remembered.secrets["openplay-alice"] = "s3cret"
        for (method in listOf("authSetPeerNonce", "authCheck", "authProof")) {
            engine.failOn.clear()
            g.onMessage(connection, InetAddress.getByName("10.1.0.$connection"), request(paired = true), viaRelay = false)
            allow(g, connection)
            val nonce = (transport.to(connection).last() as SignalingMessage.AuthChallenge).nonce
            engine.failOn[method] = RuntimeException(method)
            g.onMessage(
                connection,
                InetAddress.getByName("10.1.0.$connection"),
                SignalingMessage.AuthResponse("5e", FakePairingEngine.senderAuthProof("s3cret", nonce, "5e")),
                viaRelay = false,
            )
            assertEquals(reject(RejectReason.NOT_PAIRED), transport.to(connection).last(), method)
            assertFalse(g.isAdmitted(connection), method)
            assertClean(g)
            connection++
        }
    }

    @Test
    fun `an Error while checking an answer refuses, then propagates`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        val code = shown(g).code
        engine.failOn["checkProof"] = StackOverflowError("test")
        assertThrows<StackOverflowError> { g.onMessage(1, alice, right(code), viaRelay = false) }
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(1).last())
        assertFalse(g.isAdmitted(1))
        assertClean(g)
    }

    @Test
    fun `an accept that cannot be sent lets nobody in`() {
        val g = gate()
        transport.failSend = { if (it is SignalingMessage.SessionAccept) IllegalStateException("socket") else null }
        g.onMessage(1, alice, request(), viaRelay = false)
        allow(g, 1)
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        assertFalse(g.isAdmitted(1))
        assertEquals(reject(RejectReason.WRONG_CODE), transport.to(1).last())
        assertClean(g)
    }

    @Test
    fun `deny refuses, closes and starts the cool-down, also while a code is shown`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        deny(g)
        assertEquals(listOf(reject(RejectReason.DENIED)), transport.to(1))
        assertEquals(listOf(1L), transport.closed)

        now += 10_000
        g.onMessage(2, alice, request(), viaRelay = false)
        allow(g, 2)
        deny(g)
        assertEquals(reject(RejectReason.DENIED), transport.to(2).last())
        assertClean(g)
    }

    @Test
    fun `a sender that withdraws takes its prompt or code with it`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        g.onMessage(1, alice, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertEquals(GateStatus.Waiting, g.status)
        assertEquals(emptyList<SignalingMessage>(), transport.to(1))
        g.onMessage(2, alice, request(), viaRelay = false)
        assertEquals(2L, consent(g).connection, "withdrawing is not a refusal")

        allow(g, 2)
        val code = shown(g)
        g.connectionClosed(2)
        assertClean(g)
        g.decide(2, code.prompt, accept = false, remember = false) // a late tap on a gone code
        assertFalse(g.isAdmitted(2))
    }

    @Test
    fun `a sender that withdraws is closed, and one connection never gets a second prompt`() {
        val g = gate()
        g.onMessage(1, alice, request(), viaRelay = false)
        g.onMessage(1, alice, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertEquals(listOf(1L), transport.closed, "withdrawing closes the connection, as session.rs does")
        // Asking again with another name on the same connection: busy and closed (gate.rs `prompted`).
        g.onMessage(1, alice, request("Mallory"), viaRelay = false)
        assertEquals(GateStatus.Waiting, g.status, "no second prompt on one connection")
        assertEquals(listOf(reject(RejectReason.BUSY)), transport.to(1))
        assertEquals(listOf(1L, 1L), transport.closed)
        // Also after Deny or a wrong code the connection is done for good.
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        deny(g)
        now += 1_000_000
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        assertEquals(GateStatus.Waiting, g.status)
        assertEquals(reject(RejectReason.BUSY), transport.to(2).last())
        // A gone connection is forgotten.
        g.connectionClosed(1)
        g.onMessage(1, alice, request(), viaRelay = false)
        assertTrue(g.status is GateStatus.PendingConsent)
    }

    @Test
    fun `a closed gate frees every handle, forgets every session and ignores a reused connection id`() {
        val g = gate(GateConfig("Room", maxScreens = 2))
        ProtocolFixturesTest.admit(g, engine, transport, 1, alice)
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        allow(g, 2)
        val code = shown(g)
        g.close()
        assertClean(g)
        assertTrue(g.admitted.isEmpty())
        // A new server's connection 1 and 2: nothing is inherited, nothing is answered.
        val before = transport.sent.size
        g.onMessage(2, bob, right(code.code), viaRelay = false)
        g.decide(2, code.prompt, accept = true, remember = false)
        g.onMessage(1, alice, request(), viaRelay = false)
        assertFalse(g.isAdmitted(1))
        assertEquals(GateStatus.Waiting, g.status)
        assertEquals(before, transport.sent.size)
    }

    @Test
    fun `a session ending leaves another sender's prompt on screen`() {
        val g = gate(GateConfig("Room", maxScreens = 3))
        ProtocolFixturesTest.admit(g, engine, transport, 1, alice)
        ProtocolFixturesTest.admit(g, engine, transport, 3, InetAddress.getByName("192.0.2.30"))
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        val prompt = g.status
        g.onMessage(1, alice, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertEquals(prompt, g.status, "after the owner's SessionEnd")
        g.endSession(3)
        assertEquals(prompt, g.status, "after the person took a sender off")
        assertTrue(g.admitted.isEmpty())
    }

    @Test
    fun `a session ending leaves another sender's code on screen`() {
        val g = gate(GateConfig("Room", maxScreens = 2))
        ProtocolFixturesTest.admit(g, engine, transport, 1, alice)
        g.onMessage(2, bob, request("Bob", "openplay-bob"), viaRelay = false)
        allow(g, 2)
        val code = g.status
        g.connectionClosed(1)
        assertEquals(code, g.status, "after the connection dropped")
        assertFalse(g.isAdmitted(1))
        g.onMessage(2, bob, right(shown(g).code), viaRelay = false)
        assertTrue(g.isAdmitted(2))
    }

    @Test
    fun `only the owner can end a session`() {
        val g = gate(GateConfig("Room", maxScreens = 2))
        ProtocolFixturesTest.admit(g, engine, transport, 1, alice)
        g.onMessage(2, bob, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertTrue(g.isAdmitted(1))
        g.onMessage(1, alice, SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), viaRelay = false)
        assertFalse(g.isAdmitted(1))
        assertEquals(SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED), transport.to(1).last())
    }

    @Test
    fun `abilities are ignored before admission and answered after`() {
        val g = gate()
        val ask = SignalingMessage.Ability(AbilityMessage("files", AbilityAction.Request))
        g.onMessage(1, alice, ask, viaRelay = false) // a stranger
        g.onMessage(1, alice, request(), viaRelay = false)
        g.onMessage(1, alice, ask, viaRelay = false) // a prompt is up
        allow(g, 1)
        g.onMessage(1, alice, ask, viaRelay = false) // the code is up
        assertTrue(transport.to(1).none { it is SignalingMessage.Ability })
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        transport.clear()
        g.onMessage(1, alice, ask, viaRelay = false)
        g.onMessage(1, alice, SignalingMessage.Ability(AbilityMessage("files", AbilityAction.Stop)), viaRelay = false)
        assertEquals(
            listOf(SignalingMessage.Ability(AbilityMessage("files", AbilityAction.Deny(AbilityDenyReason.UNSUPPORTED)))),
            transport.to(1),
            "a request is unsupported on Android for now; a stop gets no answer",
        )
    }

    @Test
    fun `with a handler, abilities of an admitted sender go to it and nothing is answered for it`() {
        val handed = ArrayList<Pair<ConnectionId, AbilityMessage>>()
        val g = Gate(GateConfig("Meeting Room"), engine, remembered, fingerprint, transport, { now }, { failures += it }) { c, m ->
            handed += c to m
        }
        val ask = AbilityMessage("files", AbilityAction.Request)
        g.onMessage(1, alice, SignalingMessage.Ability(ask), viaRelay = false) // a stranger
        g.onMessage(1, alice, request(), viaRelay = false)
        g.onMessage(1, alice, SignalingMessage.Ability(ask), viaRelay = false) // a prompt is up
        allow(g, 1)
        g.onMessage(1, alice, SignalingMessage.Ability(ask), viaRelay = false) // the code is up
        assertTrue(handed.isEmpty(), "nothing before admission")
        g.onMessage(1, alice, right(shown(g).code), viaRelay = false)
        transport.clear()
        g.onMessage(1, alice, SignalingMessage.Ability(ask), viaRelay = false)
        assertEquals(listOf(1L to ask), handed)
        assertTrue(transport.to(1).isEmpty(), "the handler answers, not the gate")
    }

    @Test
    fun `version and codec are checked before anything else`() {
        val g = gate()
        g.onMessage(1, alice, request().copy(protocolVersion = 2u), viaRelay = false)
        g.onMessage(2, alice, request().copy(capabilities = Capabilities(listOf("vp8"), emptyList(), null, null, true)), viaRelay = false)
        assertEquals(listOf(reject(RejectReason.VERSION_MISMATCH)), transport.to(1))
        assertEquals(listOf(reject(RejectReason.NO_COMPATIBLE_CODECS)), transport.to(2))
        assertEquals(GateStatus.Waiting, g.status)
    }

    @Test
    fun `every name in check_name json reaches the prompt as is, or never`() {
        for (case in Fixtures.cases(Fixtures.load("protocol/check_name.json"))) {
            val g = gate()
            transport.clear()
            val input = case.string("input")
            g.onMessage(1, alice, request(name = input), viaRelay = false)
            if (case.getValue("ok").jsonPrimitive.content == "true") {
                assertEquals(input, consent(g).senderName, case.string("name") + ": shown exactly, never trimmed")
            } else {
                assertEquals(GateStatus.Waiting, g.status, case.string("name"))
                assertEquals(emptyList<SignalingMessage>(), transport.to(1), case.string("name") + ": dropped with no reply")
            }
        }
    }
}
