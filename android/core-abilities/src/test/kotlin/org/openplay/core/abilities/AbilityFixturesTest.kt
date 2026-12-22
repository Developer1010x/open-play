package org.openplay.core.abilities

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import org.openplay.core.protocol.checkAbilityKind
import java.io.File

/**
 * Replays `fixtures/abilities/abilities.json` and `grants.json`, written by
 * `crates/abilities/openplay-abilities/tests/fixtures.rs` from the real Rust
 * `Ability` and `Abilities`. A change on either side fails one of them.
 */
class AbilityFixturesTest {
    private fun load(name: String): JsonObject {
        val dir = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        return Json.parseToJsonElement(File(dir, "abilities/$name").readText()).jsonObject
    }

    private fun JsonElement.str(): String = jsonPrimitive.content

    private fun JsonObject.str(key: String): String = getValue(key).str()

    @Test
    fun `wire names, always and prompt text match Rust`() {
        val file = load("abilities.json")
        val rows = file.getValue("abilities").jsonArray.map { it.jsonObject }
        // Same set, same order (grants are listed in it).
        assertEquals(rows.map { it.str("wire") }, Ability.entries.map { it.wire })
        for (row in rows) {
            val ability = Ability.fromWire(row.str("wire"))!!
            assertEquals(row.getValue("allows_always").jsonPrimitive.boolean, ability.allowsAlways, ability.wire)
            assertEquals(row.str("prompt_text"), ability.promptText, ability.wire)
            // Every ability name is also a valid `kind` on the wire.
            checkAbilityKind(ability.wire)
        }
        assertEquals(file.str("default_scope"), Scope.DEFAULT.wire)
        assertEquals(file.getValue("scopes").jsonArray.map { it.str() }, Scope.entries.map { it.wire })
        for (name in file.getValue("not_abilities").jsonArray) {
            assertNull(Ability.fromWire(name.str()), name.str())
        }
        for (case in file.getValue("prompt_text").jsonArray.map { it.jsonObject }) {
            val a = Abilities { false }
            val result = a.request(LAPTOP, case.str("display_name"), Ability.fromWire(case.str("ability"))!!, Scope.SESSION)
            assertEquals(case.str("text"), (result as RequestResult.Prompted).prompt.text)
        }
    }

    @TestFactory
    fun `grant and prompt decision table matches Rust`(): List<DynamicTest> {
        val file = load("grants.json")
        val devices = file.getValue("devices").jsonObject
        assertEquals(LAPTOP, devices.str("laptop"))
        assertEquals(PHONE, devices.str("phone"))
        return file.getValue("cases").jsonArray.map { it.jsonObject }.map { case ->
            DynamicTest.dynamicTest(case.str("name")) {
                val remembered = FakeRemembered()
                val abilities = Abilities(remembered)
                val opened = ArrayList<PromptId?>()
                case.getValue("steps").jsonArray.map { it.jsonObject }.forEachIndexed { i, step ->
                    var prompt: PromptId? = null
                    val got: JsonElement = when (val what = step.str("do")) {
                        "request" -> when (
                            val r = abilities.request(
                                step.str("device"),
                                step.str("name"),
                                Ability.fromWire(step.str("ability"))!!,
                                Scope.fromWire(step.str("scope"))!!,
                            )
                        ) {
                            is RequestResult.Prompted -> {
                                prompt = r.prompt.id
                                JsonPrimitive("prompt")
                            }
                            is RequestResult.Refused -> JsonPrimitive(
                                when (val e = r.error) {
                                    RequestError.Busy -> "busy"
                                    is RequestError.Invalid -> "invalid: ${e.reason}"
                                    is RequestError.AlwaysNotOffered -> {
                                        assertEquals(step.str("ability"), e.ability.wire)
                                        "always_not_offered"
                                    }
                                    RequestError.NotRemembered -> "not_remembered"
                                    RequestError.AlreadyGranted -> "already_granted"
                                },
                            )
                        }
                        "decide" -> {
                            val id = opened[step.getValue("prompt_of_step").jsonPrimitive.int]!!
                            JsonPrimitive(
                                when (val o = abilities.decide(id, step.getValue("allow").jsonPrimitive.boolean)) {
                                    is Outcome.Granted -> "granted: ${o.grant.scope.wire}"
                                    is Outcome.Denied -> "denied: ${o.deviceId} ${o.ability.wire}"
                                    Outcome.Stale -> "stale"
                                },
                            )
                        }
                        "withdraw" -> JsonPrimitive(abilities.withdraw(step.str("device")))
                        "stop" -> JsonPrimitive(abilities.stop(step.str("device"), Ability.fromWire(step.str("ability"))!!))
                        "end_session" -> JsonNull.also { abilities.endSession(step.str("device")) }
                        "forget_device" -> JsonNull.also { abilities.forgetDevice(step.str("device")) }
                        "remember" -> JsonNull.also { remembered.ids += step.str("device") }
                        "unremember" -> JsonNull.also { remembered.ids -= step.str("device") }
                        "is_granted" ->
                            JsonPrimitive(abilities.isGranted(step.str("device"), Ability.fromWire(step.str("ability"))!!))
                        else -> error("unknown step $what")
                    }
                    opened += prompt
                    val where = "${case.str("name")} step $i (${step.str("do")})"
                    assertEquals(step.getValue("expect"), got, "$where: expect")
                    assertEquals(step.getValue("prompt"), promptJson(abilities.prompt), "$where: prompt")
                    assertEquals(step.getValue("grants"), grantsJson(abilities.grants), "$where: grants")
                }
            }
        }
    }

    private fun promptJson(p: ConsentPrompt?): JsonElement = if (p == null) {
        JsonNull
    } else {
        JsonObject(
            mapOf(
                "device" to JsonPrimitive(p.deviceId),
                "name" to JsonPrimitive(p.displayName),
                "ability" to JsonPrimitive(p.ability.wire),
                "scope" to JsonPrimitive(p.scope.wire),
                "text" to JsonPrimitive(p.text),
            ),
        )
    }

    private fun grantsJson(grants: List<Grant>): JsonElement = JsonArray(
        grants.map { g ->
            JsonArray(listOf(JsonPrimitive(g.deviceId), JsonPrimitive(g.ability.wire), JsonPrimitive(g.scope.wire)))
        },
    )
}
