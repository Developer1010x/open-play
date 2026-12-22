package org.openplay.core.protocol

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File
import java.net.InetAddress

/**
 * Replays `fixtures/reach/gate.json`: the gate's rules for a sender that came
 * through a Reach relay, as the Rust receiver's session loop runs them
 * (`reach_gate_fixtures` in crates/apps/openplay-receiver/src/net/tests.rs).
 * After every step the Kotlin [Gate] must have sent the same replies, closed the
 * same connections, show the same screen, hold the same senders and have
 * remembered as many devices.
 *
 * The engine is [FakePairingEngine]: the code exchange itself is pinned by
 * `crypto/code_exchange.json`; these pin what the gate does around it.
 */
class ReachGateFixturesTest {
    private val file = Fixtures.load("reach/gate.json")

    private class Run(maxScreens: Int, remembered: List<String>, reachOn: Boolean) {
        val transport = RecordingTransport()
        val engine = FakePairingEngine()
        val store = MemoryRemembered().apply { remembered.forEach { secrets[it] = "secret" } }
        val gate = Gate(GateConfig("Board", maxScreens = maxScreens), engine, store, "a1".repeat(32), transport, { 0L })
        private var seen = 0

        init {
            gate.setReach(reachOn)
        }

        fun run(step: JsonObject): JsonObject {
            val connection = step["connection"]?.jsonPrimitive?.long ?: 0L
            val viaRelay = step["via_relay"]?.jsonPrimitive?.boolean ?: false
            val peer = InetAddress.getByName(step.optString("peer") ?: "192.0.2.1")
            when (step.string("do")) {
                "request" -> gate.onMessage(
                    connection,
                    peer,
                    SignalingMessage.SessionRequest(
                        senderId = step.string("sender_id"),
                        displayName = step.string("name"),
                        protocolVersion = PROTOCOL_VERSION,
                        capabilities = Capabilities(listOf("h264"), emptyList(), null, 30u, false),
                        paired = step.getValue("paired").jsonPrimitive.boolean,
                    ),
                    viaRelay,
                )
                "decide" -> {
                    val prompt = when (val s = gate.status) {
                        is GateStatus.PendingConsent -> s.prompt.takeIf { s.connection == connection }
                        is GateStatus.ShowingCode -> s.prompt.takeIf { s.connection == connection }
                        GateStatus.Waiting -> null
                    } ?: PromptId(-1)
                    gate.decide(
                        connection,
                        prompt,
                        step.getValue("accept").jsonPrimitive.boolean,
                        step.getValue("remember").jsonPrimitive.boolean,
                    )
                }
                "code" -> {
                    val code = if (step.getValue("right").jsonPrimitive.boolean) {
                        (gate.status as GateStatus.ShowingCode).code
                    } else {
                        "999999"
                    }
                    gate.onMessage(connection, peer, SignalingMessage.PairingResponse("41cd", FakePairingEngine.senderProof(code)), viaRelay)
                }
                "auth" -> {
                    val nonce = transport.to(connection).filterIsInstance<SignalingMessage.AuthChallenge>().last().nonce
                    val secret = store.secrets.getValue(step.string("sender_id"))
                    val proof = FakePairingEngine.senderAuthProof(secret, nonce, "mine")
                    gate.onMessage(connection, peer, SignalingMessage.AuthResponse("mine", proof), viaRelay)
                }
                "reach" -> gate.setReach(step.getValue("on").jsonPrimitive.boolean)
                else -> error("unknown step $step")
            }
            return observe()
        }

        private fun observe(): JsonObject {
            val fresh = transport.sent.drop(seen).sortedBy { it.first }
            seen = transport.sent.size
            return buildJsonObject {
                put(
                    "sent",
                    buildJsonArray {
                        fresh.forEach { (connection, message) ->
                            val wire = Json.parseToJsonElement(SignalingCodec.encode(message)).jsonObject
                            add(
                                buildJsonObject {
                                    put("connection", connection)
                                    put("type", wire.getValue("type"))
                                    wire["reason"]?.let { put("reason", it) }
                                },
                            )
                        }
                    },
                )
                put("closed", buildJsonArray { transport.closed.distinct().sorted().forEach { add(Json.parseToJsonElement("$it")) } })
                put(
                    "status",
                    when (val s = gate.status) {
                        GateStatus.Waiting -> buildJsonObject { put("kind", "waiting") }
                        is GateStatus.PendingConsent -> status("pending_consent", s.senderName, s.connection, s.viaRelay)
                        is GateStatus.ShowingCode -> status("showing_code", s.senderName, s.connection, s.viaRelay)
                    },
                )
                put("admitted", buildJsonArray { gate.admitted.forEach { add(Json.parseToJsonElement("${it.connection}")) } })
                put("remembered", store.secrets.size)
            }
        }

        private fun status(kind: String, sender: String, connection: ConnectionId, viaRelay: Boolean) = buildJsonObject {
            put("kind", kind)
            put("sender", sender)
            put("connection", connection)
            put("via_relay", viaRelay)
        }
    }

    @Test
    fun `every script gives what the Rust session loop gave, after every step`() {
        val maxScreens = file.getValue("max_screens").jsonPrimitive.int
        val cases = Fixtures.cases(file)
        assertTrue(cases.size >= 10, "the fixture lost scripts")
        for (case in cases) {
            val run = Run(
                maxScreens,
                case.array("remembered").map { it.jsonPrimitive.content },
                case.getValue("reach_on").jsonPrimitive.boolean,
            )
            case.array("steps").forEachIndexed { i, element ->
                val step = element.jsonObject
                val got = run.run(step.getValue("step").jsonObject)
                assertEquals(normal(step.getValue("after")), normal(got), "${case.string("name")}, step $i: ${step["step"]}")
            }
            assertEquals(emptySet<Long>(), run.engine.live, "${case.string("name")}: every handle is freed")
        }
    }

    /** Keys sorted, as serde_json writes them, so the two compare as text. */
    private fun normal(e: JsonElement): String = when (e) {
        is JsonObject -> e.entries.sortedBy { it.key }.joinToString(",", "{", "}") { "\"${it.key}\":${normal(it.value)}" }
        is kotlinx.serialization.json.JsonArray -> e.joinToString(",", "[", "]") { normal(it) }
        else -> e.toString()
    }

    @Test
    fun `the Reach texts are the Rust receiver's, word for word`() {
        val source = File(Fixtures.dir, "../crates/apps/openplay-receiver/src/window/prompt.rs").readText()
        assertEquals(rustString(source, "VIA_RELAY"), ReachText.PROMPT)
        assertEquals(rustString(source, "CODE_VIA_RELAY"), ReachText.CODE)
    }

    /** The `&str` constant [name] in [source], with Rust's `\` line continuations joined. */
    private fun rustString(source: String, name: String): String {
        val start = Regex("""const $name: &str =\s*"""").find(source) ?: error("no $name in prompt.rs")
        val end = source.indexOf("\";", start.range.last + 1)
        val literal = source.substring(start.range.last + 1, end)
        assertTrue('"' !in literal && !Regex("""\\[^\n]""").containsMatchIn(literal), "$name holds escapes this reader does not handle")
        return literal.replace(Regex("""\\\n\s*"""), "")
    }
}
