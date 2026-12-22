package org.openplay.core.reach

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/**
 * Replays the files in `fixtures/reach`, written by `crates/net/openplay-reach/src/id/fixtures.rs`
 * (fixtures/README.md). A change to the Rust ID, messages or address parsing
 * changes the files, and this fails until the Kotlin port follows.
 */
class ReachFixturesTest {
    private fun fixture(name: String): JsonObject {
        val dir = System.getProperty("openplay.fixtures") ?: error("openplay.fixtures is not set; run the tests through Gradle")
        return Json.parseToJsonElement(File(dir, "reach/$name").readText()).jsonObject
    }

    private val JsonElement.str: String get() = jsonPrimitive.content

    @Test
    fun `every ID is written as Rust writes it`() {
        val ids = fixture("ids.json")
        assertEquals(ReachId.ALPHABET, ids["alphabet"]!!.str)
        val cases = ids["cases"]!!.jsonArray
        assertTrue(cases.size >= 40)
        for (case in cases) {
            val values = case.jsonObject["values"]!!.jsonArray.map { it.jsonPrimitive.int }.toIntArray()
            val id = ReachId.ofValues(values)
            assertEquals(case.jsonObject["text"]!!.str, id.toText(), values.joinToString())
            assertEquals(id, ReachId.parse(id.toText()))
        }
        val first = ReachId.ofValues(cases[0].jsonObject["values"]!!.jsonArray.map { it.jsonPrimitive.int }.toIntArray())
        assertEquals(ids["debug_of_first_case"]!!.str, first.toString())
    }

    @Test
    fun `typed text is read as Rust reads it`() {
        val parsed = fixture("ids.json")["parsed"]!!.jsonArray
        assertTrue(parsed.size >= 60)
        for (case in parsed.map { it.jsonObject }) {
            val typed = case["typed"]!!.str
            val got = ReachId.parse(typed)
            val ok = case["ok"]
            if (ok != null) {
                assertEquals(ok.str, got?.toText(), "typed ${escape(typed)}")
            } else {
                assertNull(got, "typed ${escape(typed)}")
                assertEquals(case["error"]!!.str, ReachId.INVALID)
            }
        }
    }

    @Test
    fun `relay messages are written and read as serde does`() {
        val messages = fixture("messages.json")
        assertEquals(Relay.PARK_PATH, messages["park_path"]!!.str)
        assertEquals(Relay.CONNECT_PATH, messages["connect_path"]!!.str)
        assertEquals(Relay.MAX_FRAME_BYTES, messages["max_frame_bytes"]!!.jsonPrimitive.int)
        assertEquals(Relay.MAX_ID_TTL_SECS, messages["max_id_ttl_secs"]!!.jsonPrimitive.long)
        assertEquals(Relay.PING_INTERVAL_SECS, messages["ping_interval_secs"]!!.jsonPrimitive.long)

        for (case in messages["written"]!!.jsonArray.map { it.jsonObject }) {
            val message = message(case["message"]!!.jsonObject)
            assertEquals(case["wire"]!!.str, RelayMessage.encode(message))
            assertEquals(message, RelayMessage.decode(case["wire"]!!.str))
        }
        val read = messages["read"]!!.jsonArray.map { it.jsonObject }
        assertTrue(read.size >= 50)
        for (case in read) {
            val input = case["input"]!!.str
            val expected = case["ok"]!!.let { if (it is JsonNull) null else message(it.jsonObject) }
            assertEquals(expected, RelayMessage.decode(input), "input ${escape(input)}")
        }
    }

    @Test
    fun `the connect request is written and read as Rust does`() {
        val request = fixture("messages.json")["connect_request"]!!.jsonObject
        assertEquals(request["wire"]!!.str, ConnectRequest.encode(ReachId.of(request["for"]!!.str)))
        for (case in request["parse"]!!.jsonArray.map { it.jsonObject }) {
            val input = case["input"]!!.str
            val id = case["id"]!!.let { if (it is JsonNull) null else it.str }
            assertEquals(id, ConnectRequest.parse(input)?.toText(), "input ${escape(input)}")
        }
    }

    @Test
    fun `relay addresses are read as Rust reads them, refusing more only where named`() {
        val cases = fixture("addresses.json")["cases"]!!.jsonArray.map { it.jsonObject }
        assertTrue(cases.size >= 30)
        val seenRefuseMore = mutableSetOf<String>()
        for (case in cases) {
            val typed = case["typed"]!!.str
            val got = try {
                Result.success(RelayAddress.parse(typed).toString())
            } catch (e: ReachException) {
                assertEquals(ReachError.BAD_ADDRESS, e.error)
                Result.failure(e)
            }
            val ok = case["ok"]?.str
            if (typed in REFUSED_MORE_THAN_RUST) {
                assertTrue(ok != null && got.isFailure, "$typed is listed as refused more, but Rust ${case}")
                seenRefuseMore += typed
                continue
            }
            if (ok != null) {
                assertEquals(ok, got.getOrNull(), "typed ${escape(typed)}")
            } else {
                assertEquals(case["error"]!!.str, got.exceptionOrNull()?.message, "typed ${escape(typed)}")
            }
        }
        // A stale entry in the list would hide nothing, but would mislead: keep it exact.
        assertEquals(REFUSED_MORE_THAN_RUST, seenRefuseMore)
    }

    private fun message(o: JsonObject): RelayMessage = when (o["kind"]!!.str) {
        "parked" -> RelayMessage.Parked(o["id"]!!.str, o["ttl_secs"]!!.str.toULong())
        "paired" -> RelayMessage.Paired(o["value"]!!.jsonPrimitive.boolean)
        "error" -> RelayMessage.Error(Refusal.entries.single { it.wire == o["refusal"]!!.str })
        else -> error("unknown kind $o")
    }

    private fun escape(text: String): String =
        text.map { if (it.code < 0x20 || it.code > 0x7E) "\\u%04x".format(it.code) else it.toString() }.joinToString("")

    companion object {
        /**
         * Rust's `url` crate reads `wss:///path` as the host `path` (it skips extra
         * slashes in a special scheme). We refuse it: nobody types that for a host.
         */
        val REFUSED_MORE_THAN_RUST = setOf("wss:///path")
    }
}
