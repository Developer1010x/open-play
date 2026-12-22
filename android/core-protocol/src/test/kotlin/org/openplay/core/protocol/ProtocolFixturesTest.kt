package org.openplay.core.protocol

import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import org.junit.jupiter.api.assertThrows
import java.net.InetAddress

/**
 * Replays every case in fixtures/protocol (fixtures/README.md). One dynamic
 * test per case, named after it. Cases whose name ends in `_rust_quirk` are
 * skipped by that suffix, as the README allows: Rust leniency a port may refuse.
 */
class ProtocolFixturesTest {
    private val messages = Fixtures.load("protocol/messages.json")
    private val inputs = Fixtures.load("protocol/inputs.json")
    private val names = Fixtures.load("protocol/check_name.json")

    @Test
    fun `fixtures are for this protocol version and these limits`() {
        assertEquals(PROTOCOL_VERSION.toInt(), messages.getValue("protocol_version").jsonPrimitive.int)
        assertEquals(PROTOCOL_VERSION.toInt(), inputs.getValue("protocol_version").jsonPrimitive.int)
        assertEquals(MAX_NAME_CHARS, names.getValue("max_name_chars").jsonPrimitive.int)
    }

    @TestFactory
    fun `messages json - each wire text parses, validates and is written back byte for byte`(): List<DynamicTest> =
        Fixtures.cases(messages).map { case ->
            dynamicTest(case.string("name")) {
                val wire = case.string("wire")
                val message = SignalingCodec.read(wire)
                assertEquals(wire, SignalingCodec.encode(message), "encode(decode(wire)) must be the same text")
                assertEquals(case.string("family"), message.family.name.lowercase())
            }
        }

    @TestFactory
    fun `inputs json - refused and accepted as Rust does`(): List<DynamicTest> =
        Fixtures.cases(inputs).map { case ->
            val name = case.string("name")
            dynamicTest(name) {
                assumeTrue(!name.endsWith("_rust_quirk"), "Rust-only leniency; fixtures/README.md lets a port refuse it")
                val input = case.string("input")
                when (val expect = case.string("expect")) {
                    "refused" -> when (val by = case.string("refused_by")) {
                        "parse" -> assertThrows<ParseException> { SignalingCodec.decode(input) }
                        "validate" -> {
                            val decoded = SignalingCodec.decode(input)
                            val e = assertThrows<ValidationException> { decoded.validate() }
                            assertEquals(case.string("error"), e.message)
                        }
                        else -> error("unknown refused_by $by")
                    }
                    "accepted" -> {
                        val message = SignalingCodec.read(input)
                        assertEquals(case.string("read_as"), SignalingCodec.encode(message))
                        checkReceiverReply(message, case.optString("receiver_reply"), case.optString("receiver_reply_when"))
                    }
                    else -> error("unknown expect $expect")
                }
            }
        }

    /**
     * `receiver_reply` is what the receiver sends by itself; `receiver_reply_when`
     * says when. `before_allow`: the gate's checks on a session request. `after_admit`:
     * only on a connection with an admitted session. Checked both ways: the
     * reply comes in that state and in no earlier one.
     */
    private fun checkReceiverReply(message: SignalingMessage, expected: String?, whenSent: String?) {
        assertEquals(expected == null, whenSent == null, "receiver_reply and receiver_reply_when go together")
        val transport = RecordingTransport()
        val engine = FakePairingEngine()
        val gate = Gate(GateConfig("Room"), engine, MemoryRemembered(), "a1".repeat(32), transport)
        val peer = InetAddress.getByName("192.0.2.1")

        // A stranger: only a `before_allow` reply may come.
        gate.onMessage(1, peer, message, viaRelay = false)
        if (whenSent == "before_allow") {
            assertEquals(listOf(expected), transport.to(1).map(SignalingCodec::encode))
            assertEquals(GateStatus.Waiting, gate.status)
            return
        }
        assertEquals(emptyList<String>(), transport.to(1).map(SignalingCodec::encode), "no reply before Allow")
        if (message is SignalingMessage.SessionRequest) {
            val status = gate.status as GateStatus.PendingConsent
            assertEquals(message.displayName to 1L, status.senderName to status.connection)
        }

        // The same message on an admitted connection. Only abilities: a
        // session_end there ends the session, which is a teardown and not a
        // `receiver_reply` (the Rust receiver does the same).
        if (message is SignalingMessage.Ability) {
            admit(gate, engine, transport, 2, peer)
            transport.clear()
            gate.onMessage(2, peer, message, viaRelay = false)
            val replies = transport.to(2).map(SignalingCodec::encode)
            when (whenSent) {
                "after_admit" -> assertEquals(listOf(expected), replies)
                null -> assertEquals(emptyList<String>(), replies)
                else -> error("unknown receiver_reply_when $whenSent")
            }
        } else {
            assertEquals(null, whenSent, "only ability messages are replied to after admission")
        }
    }

    @TestFactory
    fun `check_name json - same verdict and error, counted in code points`(): List<DynamicTest> =
        Fixtures.cases(names).map { case ->
            dynamicTest(case.string("name")) {
                val input = case.string("input")
                assertEquals(case.getValue("chars").jsonPrimitive.int, input.codePointCount(0, input.length))
                assertEquals(case.getValue("utf16_units").jsonPrimitive.int, input.length)
                val codePoints = input.codePoints().toArray().map { "U+%04X".format(it) }
                assertEquals(case.array("code_points").map { it.jsonPrimitive.content }, codePoints)
                val error = runCatching { checkName("display_name", input) }.exceptionOrNull()
                if (case.getValue("ok").jsonPrimitive.content == "true") {
                    assertEquals(null, error?.message)
                } else {
                    assertTrue(error is ValidationException, "must be refused")
                    assertEquals(case.string("error"), error!!.message)
                }
            }
        }

    companion object {
        /** Lets [connection] in through Allow and the right code. */
        fun admit(gate: Gate, engine: FakePairingEngine, transport: RecordingTransport, connection: ConnectionId, peer: InetAddress) {
            val request = SignalingCodec.read(
                """{"type":"session_request","sender_id":"s$connection","display_name":"Sender $connection",""" +
                    """"protocol_version":3,"capabilities":{"video_codecs":["h264"],"audio_codecs":[],"supports_cursor":true}}""",
            )
            gate.onMessage(connection, peer, request, viaRelay = false)
            gate.decide(connection, (gate.status as GateStatus.PendingConsent).prompt, accept = true, remember = false)
            val code = (gate.status as GateStatus.ShowingCode).code
            gate.onMessage(connection, peer, SignalingMessage.PairingResponse("41cd", FakePairingEngine.senderProof(code)), viaRelay = false)
            check(gate.isAdmitted(connection)) { "setup: not admitted; sent ${transport.to(connection)}" }
            check(engine.live.isEmpty())
        }
    }
}
