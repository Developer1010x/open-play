package org.openplay.core.crypto

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ReceiverSession
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.GateTransport
import org.openplay.core.protocol.PairingEngine
import org.openplay.core.protocol.SignalingMessage
import java.io.File
import java.net.InetAddress
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import java.util.Collections
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

/**
 * A Rust sender against the Kotlin receiver, over loopback TLS: the Kotlin
 * [SignalingServer], [ReceiverSession], [Gate], [JniPairingEngine] (the real
 * `pairing.rs`) and [PairedSendersFile], and on the other end
 * `crates/net/openplay-signaling/examples/pairing_probe.rs`, which makes the
 * sender's `openplay_crypto::pairing` calls in the order of
 * `openplay-sender`'s handshake.rs (that code is private to its crate; see the
 * probe's header for what differs).
 *
 * Every test also checks, in [stop], that the Kotlin gate sent no
 * `SessionAccept` that a passed proof check did not come before ([trace]). The
 * tests named "a broken receiver" put a test-only [tamper] between the gate and
 * the wire, to show that the sender refuses an accept the receiver has not
 * earned; the gate itself is unchanged in them.
 *
 * Skipped unless both `-Popenplay.jniLib` and `-Popenplay.rustSender` are set;
 * `scripts/android-pairing-interop` builds both and runs this class.
 */
class RustSenderInteropTest {
    private val probePath = System.getProperty("openplay.rustSender").orEmpty()

    @TempDir
    lateinit var dir: Path

    private val events = LinkedBlockingQueue<ServerEvent>(64)
    private val now = AtomicLong(1_000_000)
    private val logs = Collections.synchronizedList(mutableListOf<String>())
    private lateinit var identity: ReceiverIdentity
    private lateinit var server: SignalingServer
    private lateinit var session: ReceiverSession
    private lateinit var senders: PairedSendersFile
    private val probes = mutableListOf<Probe>()

    /** In order: each proof check the gate made and its result, and each message it sent. */
    private val trace = Collections.synchronizedList(mutableListOf<String>())

    /** What goes on the wire for each message the gate sends. Test-only; the default is the message itself. */
    @Volatile
    private var tamper: (SignalingMessage) -> List<SignalingMessage> = { listOf(it) }

    /** The real engine, with each proof check written to [trace]. */
    private class TracedEngine(private val real: PairingEngine, private val trace: MutableList<String>) : PairingEngine by real {
        override fun checkProof(handle: Long, proof: ByteArray) = real.checkProof(handle, proof).also { trace += "code proof ${if (it) "passed" else "failed"}" }

        override fun authCheck(handle: Long, proof: ByteArray) = real.authCheck(handle, proof).also { trace += "secret proof ${if (it) "passed" else "failed"}" }
    }

    @BeforeEach
    fun start() {
        assumeTrue(probePath.isNotEmpty(), "set -Popenplay.rustSender to the built pairing_probe")
        Jni.assumeLoaded()
        identity = ReceiverIdentity.loadOrGenerate(dir.resolve("receiver"))
        server = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start()
        senders = PairedSendersFile(dir.resolve("receiver").resolve(PairedSendersFile.FILE_NAME))
        val wire = server.transport
        val traced = object : GateTransport {
            override fun send(connection: ConnectionId, message: SignalingMessage) {
                trace += "sent ${message::class.simpleName}"
                tamper(message).forEach { wire.send(connection, it) }
            }

            override fun close(connection: ConnectionId) = wire.close(connection)
        }
        val gate = Gate(
            GateConfig("Kotlin receiver", maxScreens = 1), TracedEngine(JniPairingEngine(), trace), senders, identity.fingerprint, traced,
            clock = { now.get() },
            onFailure = ReceiverSession.failureLog { logs += it },
        )
        session = ReceiverSession(server, events, gate, log = { logs += it }).start()
    }

    @AfterEach
    fun stop() {
        probes.forEach { it.process.destroyForcibly() }
        if (::session.isInitialized) session.close()
        if (::server.isInitialized) server.close()
        // Whatever happened, the code never reached a log line.
        assertFalse(logs.any { Regex("\\b[0-9]{6}\\b").containsMatchIn(it) }, logs.toString())
        assertAcceptsFollowProofs()
    }

    /** Each `SessionAccept` the gate sent came after a proof check that passed, one each. */
    private fun assertAcceptsFollowProofs() {
        val steps = synchronized(trace) { trace.toList() }
        var earned = 0
        for (step in steps) {
            when (step) {
                "code proof passed", "secret proof passed" -> earned++
                "sent SessionAccept" -> {
                    assertTrue(earned > 0, "the gate sent SessionAccept before a proof passed: $steps")
                    earned--
                }
            }
        }
    }

    private fun flipLast(hex: String) = hex.dropLast(1) + if (hex.last() == '0') '1' else '0'

    private val recording get() = dir.resolve("recorded-answers.jsonl").toString()

    /** One run of the Rust sender, its output read line by line. */
    private inner class Probe(vararg extra: String) {
        val process: Process = ProcessBuilder(
            listOf(File(probePath).absolutePath, "127.0.0.1:${server.port}", identity.fingerprint, dir.resolve("sender/paired-receivers.json").toString()) +
                extra,
        ).redirectErrorStream(true).start()
        private val lines = LinkedBlockingQueue<String>()
        val seen = Collections.synchronizedList(mutableListOf<String>())

        init {
            probes += this
            Thread {
                process.inputStream.bufferedReader().forEachLine {
                    println("probe: $it")
                    seen += it
                    lines += it
                }
            }.apply { isDaemon = true }.start()
        }

        /** The next line; fails on anything else first, or nothing in 10 s. */
        fun expect(line: String) {
            val got = lines.poll(10, TimeUnit.SECONDS)
            assertEquals(line, got, "probe said ${seen.toList()}")
        }

        /** Nothing more is printed in [ms]: the sender is still waiting. */
        fun quietFor(ms: Long) = assertNull(lines.poll(ms, TimeUnit.MILLISECONDS), "probe said ${seen.toList()}")

        /** Types a code at the sender, as a person reading it off the receiver. */
        fun type(code: String) {
            process.outputStream.write("$code\n".toByteArray())
            process.outputStream.flush()
        }

        fun exit(): Int {
            assertTrue(process.waitFor(15, TimeUnit.SECONDS), "the probe did not finish: ${seen.toList()}")
            return process.exitValue()
        }
    }

    private inline fun <reified T : GateStatus> awaitStatus(): T {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (System.nanoTime() < deadline) {
            (session.status as? T)?.let { return it }
            Thread.sleep(10)
        }
        error("status is ${session.status}, not ${T::class.simpleName}")
    }

    private fun awaitNobodyAdmitted() {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (session.admitted.isNotEmpty() && System.nanoTime() < deadline) Thread.sleep(10)
        assertTrue(session.admitted.isEmpty(), "the finished sender is still on screen")
    }

    private fun wrong(code: String) = ((code[0] - '0' + 1) % 10).toString() + code.substring(1)

    /** A run that types the right code. Returns once the probe exited. */
    private fun castWithCode(remember: Boolean, vararg extra: String) {
        val p = Probe(*extra)
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        assertEquals("Pairing probe", prompt.senderName)
        p.quietFor(300) // nothing reaches the sender before Allow
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = remember)
        p.expect("CODE_WANTED")
        p.type(awaitStatus<GateStatus.ShowingCode>().code)
        p.expect("CODE_SENT")
        p.expect("RECEIVER_PROVED_CODE")
        p.expect("ACCEPTED")
        assertEquals(0, p.exit())
    }

    @Test
    fun `Allow and the code shown in Kotlin let the Rust sender in, and it checks the receiver's proof`() {
        castWithCode(remember = false)
        assertEquals(0, senders.count(), "not remembered unless asked")
    }

    @Test
    fun `a wrong code is refused`() {
        val p = Probe()
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = true)
        p.expect("CODE_WANTED")
        p.type(wrong(awaitStatus<GateStatus.ShowingCode>().code))
        p.expect("CODE_SENT")
        p.expect("""REJECTED {"type":"session_reject","reason":"wrong_code"}""")
        assertEquals(5, p.exit())
        awaitStatus<GateStatus.Waiting>()
        assertTrue(session.admitted.isEmpty())
        assertEquals(0, senders.count())
    }

    @Test
    fun `a second guess on the same Allow is refused even when it is right`() {
        val p = Probe("--twice")
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        p.expect("CODE_WANTED")
        val code = awaitStatus<GateStatus.ShowingCode>().code
        p.type(wrong(code))
        p.type(code)
        p.expect("CODE_SENT")
        p.expect("CODE_SENT")
        p.expect("""REJECTED {"type":"session_reject","reason":"wrong_code"}""")
        assertEquals(5, p.exit())
        assertFalse("ACCEPTED" in p.seen)
        assertTrue(session.admitted.isEmpty())
    }

    @Test
    fun `a second sender gets busy while the first one's prompt is up`() {
        val first = Probe()
        first.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        val second = Probe()
        second.expect("CONNECTED")
        second.expect("""REJECTED {"type":"session_reject","reason":"busy"}""")
        assertEquals(5, second.exit())
        assertEquals(prompt, session.status, "the prompt on screen is still the first sender's")
        session.decide(prompt.connection, prompt.prompt, accept = false, remember = false)
        first.expect("""REJECTED {"type":"session_reject","reason":"denied"}""")
        assertEquals(5, first.exit())
    }

    @Test
    fun `a remembered sender skips the code but not Allow`() {
        castWithCode(remember = true)
        assertEquals(1, senders.count())
        assertEquals(
            "rw-------",
            PosixFilePermissions.toString(Files.getPosixFilePermissions(dir.resolve("receiver").resolve(PairedSendersFile.FILE_NAME))),
        )
        awaitNobodyAdmitted()

        // Remembered, and Deny: refused all the same.
        val denied = Probe()
        denied.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        denied.quietFor(300)
        session.decide(prompt.connection, prompt.prompt, accept = false, remember = false)
        denied.expect("""REJECTED {"type":"session_reject","reason":"denied"}""")
        assertEquals(5, denied.exit())
        now.addAndGet(11_000) // past the cool-down that Deny started

        // Remembered, and Allow: in by the secret, no code shown.
        val p = Probe()
        p.expect("CONNECTED")
        val again = awaitStatus<GateStatus.PendingConsent>()
        p.quietFor(300)
        session.decide(again.connection, again.prompt, accept = true, remember = false)
        p.expect("AUTH_SENT")
        p.expect("RECEIVER_PROVED_SECRET")
        p.expect("ACCEPTED")
        assertEquals(0, p.exit())
        assertFalse("CODE_WANTED" in p.seen)
    }
    /** A remembered sender, Allow pressed, let in by the secret. */
    private fun castRemembered(vararg extra: String) {
        val p = Probe(*extra)
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        p.expect("AUTH_SENT")
        p.expect("RECEIVER_PROVED_SECRET")
        p.expect("ACCEPTED")
        assertEquals(0, p.exit())
    }

    /** Replays [recording] on a new connection and a new Allow; expects [reason]. */
    private fun replayIsRefused(reason: String) {
        val replay = Probe("--replay", recording)
        replay.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = true)
        replay.expect("REPLAY_SENT")
        replay.expect("""REJECTED {"type":"session_reject","reason":"$reason"}""")
        assertEquals(5, replay.exit())
        assertFalse("REPLAY_CONFIRMED" in replay.seen, "the receiver confirmed a replayed answer")
        awaitStatus<GateStatus.Waiting>()
        assertTrue(session.admitted.isEmpty())
    }

    @Test
    fun `a code answer recorded from a cast that got in is refused when replayed on a new Allow`() {
        castWithCode(remember = false, "--record", recording)
        assertTrue(File(recording).readText().contains("pairing_response"))
        awaitNobodyAdmitted()
        replayIsRefused("wrong_code")
        assertEquals(0, senders.count(), "a replay is never remembered")
    }

    @Test
    fun `a code answer recorded from a refused cast is refused when replayed`() {
        val p = Probe("--record", recording)
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        p.expect("CODE_WANTED")
        p.type(wrong(awaitStatus<GateStatus.ShowingCode>().code))
        p.expect("CODE_SENT")
        p.expect("""REJECTED {"type":"session_reject","reason":"wrong_code"}""")
        assertEquals(5, p.exit())
        now.addAndGet(11_000) // past the cool-down the wrong code started
        replayIsRefused("wrong_code")
    }

    @Test
    fun `a remembered sender's answer recorded and replayed is refused, and the real sender still gets in`() {
        castWithCode(remember = true)
        awaitNobodyAdmitted()
        castRemembered("--record", recording)
        assertTrue(File(recording).readText().contains("auth_response"))
        awaitNobodyAdmitted()
        replayIsRefused("not_paired")
        assertEquals(1, senders.count(), "a replay does not make the receiver forget the real sender")
        now.addAndGet(11_000) // past the cool-down the replay started
        castRemembered()
    }

    /**
     * A broken receiver: the real gate, with [tamper] changing what reaches the
     * Rust sender. The sender must stop with [unproven] and never print ACCEPTED.
     */
    private fun brokenReceiverIsRefused(remembered: Boolean, unproven: String) {
        if (remembered) {
            castWithCode(remember = true)
            awaitNobodyAdmitted()
        }
        val storeBefore = dir.resolve("sender/paired-receivers.json").toFile().let { if (it.exists()) it.readText() else null }
        val p = Probe()
        p.expect("CONNECTED")
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        if (remembered) {
            p.expect("AUTH_SENT")
        } else {
            p.expect("CODE_WANTED")
            p.type(awaitStatus<GateStatus.ShowingCode>().code)
            p.expect("CODE_SENT")
        }
        p.expect("UNPROVEN $unproven")
        assertEquals(4, p.exit())
        assertFalse("ACCEPTED" in p.seen)
        val storeAfter = dir.resolve("sender/paired-receivers.json").toFile().let { if (it.exists()) it.readText() else null }
        assertEquals(storeBefore, storeAfter, "the sender remembered a receiver that did not prove itself")
    }

    @Test
    fun `a broken receiver that sends SessionAccept before the code is answered is refused by the sender`() {
        tamper = { if (it is SignalingMessage.PairingChallenge) listOf(it, forgedAccept()) else listOf(it) }
        brokenReceiverIsRefused(remembered = false, "the receiver accepted without a proof")
    }

    @Test
    fun `a broken receiver that leaves out its code proof is refused by the sender`() {
        tamper = { if (it is SignalingMessage.PairingConfirm) emptyList() else listOf(it) }
        brokenReceiverIsRefused(remembered = false, "the receiver accepted without a proof")
    }

    @Test
    fun `a broken receiver with a wrong code proof is refused by the sender`() {
        tamper = { if (it is SignalingMessage.PairingConfirm) listOf(it.copy(confirm = flipLast(it.confirm))) else listOf(it) }
        brokenReceiverIsRefused(remembered = false, "the receiver could not prove it knows the code")
    }

    @Test
    fun `a broken receiver that leaves out its secret proof is refused by a remembered sender`() {
        tamper = { if (it is SignalingMessage.AuthConfirm) emptyList() else listOf(it) }
        brokenReceiverIsRefused(remembered = true, "the receiver accepted without a proof")
    }

    @Test
    fun `a broken receiver with a wrong secret proof is refused by a remembered sender`() {
        tamper = { if (it is SignalingMessage.AuthConfirm) listOf(it.copy(proof = flipLast(it.proof))) else listOf(it) }
        brokenReceiverIsRefused(remembered = true, "this is not the receiver paired with earlier")
    }

    @Test
    fun `the gate sends SessionAccept only after the sender's proof passed`() {
        castWithCode(remember = true)
        awaitNobodyAdmitted()
        castRemembered()
        val steps = synchronized(trace) { trace.toList() }
        assertEquals(
            listOf(
                "sent PairingChallenge", "code proof passed", "sent PairingConfirm", "sent SessionAccept",
                "sent AuthChallenge", "secret proof passed", "sent AuthConfirm", "sent SessionAccept",
            ),
            steps.filter { it != "sent SessionEnd" },
        )
    }

    /** What a broken receiver would send in place of earning it. */
    private fun forgedAccept() = SignalingMessage.SessionAccept(
        receiverId = "Kotlin receiver",
        negotiated = org.openplay.core.protocol.NegotiatedParams(videoCodec = "h264", audioCodec = null, maxBitrateKbps = 8000u, framerate = 30u),
        dataChannels = false,
    )
}
