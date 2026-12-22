package org.openplay.core.net

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/** Replays `fixtures/discovery/txt_record.json`, written by the Rust receiver's `txt_record_fixtures`. */
class ReceiverTxtFixturesTest {
    private val fixture =
        Json.parseToJsonElement(File(System.getProperty("openplay.fixtures"), "discovery/txt_record.json").readText()).jsonObject

    @Test
    fun `service type and port are Rust's`() {
        assertEquals(fixture.getValue("service_type").jsonPrimitive.content, ReceiverTxt.SERVICE_TYPE + ".local.")
        assertEquals(fixture.getValue("default_port").jsonPrimitive.int, ReceiverTxt.DEFAULT_PORT)
    }

    @Test
    fun `the record is the one Rust advertises, key for key and in order`() {
        val cases = fixture.getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.isNotEmpty())
        for (case in cases) {
            val expected = case.getValue("properties").jsonArray.map {
                val pair = it.jsonArray
                pair[0].jsonPrimitive.content to pair[1].jsonPrimitive.content
            }
            val name = case.getValue("display_name").jsonPrimitive.content
            val actual = ReceiverTxt.properties(
                displayName = name,
                fingerprint = case.getValue("fingerprint").jsonPrimitive.content,
                port = case.getValue("port").jsonPrimitive.int,
                framerate = case.getValue("framerate").jsonPrimitive.int,
            )
            assertEquals(expected, actual, name)
        }
    }
}
