package org.openplay.core.links

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import org.openplay.core.links.pickup.LinkCheck
import org.openplay.core.links.pickup.LinkError
import org.openplay.core.links.pickup.LinkOpener
import org.openplay.core.links.pickup.LinkOutcome
import org.openplay.core.links.pickup.LinkPrompt
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.links.pickup.MAX_LINK_CHARS
import org.openplay.core.links.pickup.OfferError
import org.openplay.core.links.pickup.OfferResult
import org.openplay.core.links.pickup.validateLink

/**
 * Replays `fixtures/links/pickup.json` (written by
 * openplay-abilities/tests/pickup_fixtures.rs).
 *
 * The Kotlin check is never more permissive than Rust: every link it accepts,
 * Rust accepts with the identical normalised URL, host and flags. Where Rust
 * accepts and Kotlin refuses, the case must be in [KOTLIN_STRICTER], and every
 * name there must still be such a case, so a new difference fails here.
 */
class PickUpFixturesTest {
    private val file = LinkFixtures.load("pickup.json")

    companion object {
        /**
         * Inputs Rust accepts and this port refuses with UNSUPPORTED (it does
         * not re-implement WHATWG/UTS 46; see PickUpLink.kt). Nothing else.
         */
        val KOTLIN_STRICTER = setOf(
            // Percent-encoding Rust applies to characters outside the subset.
            "apostrophe_in_query", "quote_in_path", "lt_gt_in_path", "backtick_in_path", "braces_in_path",
            "caret_in_path", "quote_in_query", "lt_in_fragment", "backtick_in_fragment",
            // Characters Rust keeps but the subset leaves out.
            "pipe_in_path", "brackets_in_path", "hash_in_fragment", "percent_invalid", "percent_alone",
            "backslash_in_query",
            // Dot segments Rust removes.
            "percent_2e_segment", "percent_2e_2e_segment", "dot_segment", "dot_dot_segment", "dot_dot_above_root",
            // Hosts outside the subset.
            "trailing_dot_host", "dot_local_trailing", "empty_label", "leading_dot_host", "underscore_host",
            "percent_in_host", "ipv4_trailing_dot", "ipv6_v4_mapped",
            // International names and punycode: no UTS 46 here.
            "idn_cyrillic_a", "idn_mixed_script", "idn_german", "idn_fullwidth", "idn_fullwidth_dot",
            "punycode_valid", "punycode_upper",
            // Non-ASCII paths Rust encodes.
            "non_ascii_path", "non_ascii_query", "non_ascii_fragment", "emoji_path",
            // Shapes the url crate repairs.
            "no_slashes", "one_slash", "three_slashes", "backslashes", "backslash_in_path", "mixed_slashes",
            // An empty user name and password, which Rust drops.
            "userinfo_empty", "userinfo_colon_only",
        )
    }

    private fun kotlinVerdict(raw: String): JsonObject = when (val r = validateLink(raw)) {
        is LinkCheck.Ok -> buildJsonObject {
            put(
                "ok",
                buildJsonObject {
                    put("url", r.link.url)
                    put("display_host", r.link.displayHost)
                    put("is_idn", r.link.isIdn)
                    put("is_local", r.link.isLocalAddress)
                },
            )
        }
        is LinkCheck.Refused -> buildJsonObject { put("error", r.error.rustName ?: "unsupported") }
    }

    @Test
    fun limit_matches() {
        assertEquals(MAX_LINK_CHARS.toLong(), file.num("max_link_chars"))
    }

    @TestFactory
    fun links(): List<DynamicTest> = file.arr("links").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val name = case.str("name")
            val rust = case.obj("expect")
            val kotlin = kotlinVerdict(case.str("input"))
            when {
                "ok" in kotlin -> {
                    assertEquals(rust, kotlin, "$name: Kotlin accepted, so Rust must accept with the same result")
                    assertTrue(name !in KOTLIN_STRICTER, "$name is listed as a difference but now matches")
                }
                kotlin.str("error") == "unsupported" -> {
                    if ("ok" in rust) {
                        assertTrue(name in KOTLIN_STRICTER, "$name: Rust accepts, Kotlin refuses; a new difference")
                    } else {
                        assertTrue(name !in KOTLIN_STRICTER, "$name is listed as a difference but Rust refuses it")
                    }
                }
                else -> {
                    assertEquals(rust, kotlin, "$name: a refusal other than unsupported must be Rust's error")
                    assertTrue(name !in KOTLIN_STRICTER, "$name is listed as a difference but now matches")
                }
            }
        }
    }

    @Test
    fun every_listed_difference_is_a_case() {
        val names = file.arr("links").objects().map { it.str("name") }.toSet()
        assertEquals(emptySet<String>(), KOTLIN_STRICTER - names)
        // The check must not pass by refusing everything: every link Rust
        // accepts and is not listed above is accepted here (asserted per case).
        val accepted = file.arr("links").objects().count { validateLink(it.str("input")) is LinkCheck.Ok }
        val rustAccepted = file.arr("links").objects().count { "ok" in it.obj("expect") }
        assertEquals(rustAccepted - KOTLIN_STRICTER.size, accepted)
    }

    private class Opener : LinkOpener {
        val opened = mutableListOf<String>()
        override fun openUrl(url: String) {
            // As Rust's FakeUrlOpener: only a link that passes the check again.
            check(validateLink(url) is LinkCheck.Ok)
            opened.add(url)
        }
    }

    private fun linkErrorOf(rustName: String) = LinkError.entries.single { it.rustName == rustName }

    @TestFactory
    fun prompts(): List<DynamicTest> = file.arr("prompts").objects().map { script ->
        DynamicTest.dynamicTest(script.str("name")) {
            val grants = FakeGrants()
            val prompt = LinkPrompt()
            val opener = Opener()
            val ids = mutableListOf<LinkPromptId?>()
            for ((index, step) in script.arr("steps").objects().withIndex()) {
                val at = "${script.str("name")} step $index"
                val device = (step["device"] as? JsonPrimitive)?.content ?: ""
                var id: LinkPromptId? = null
                val result: kotlinx.serialization.json.JsonElement = when (step.str("op")) {
                    "grant" -> {
                        grants.grant(device, LinkAbility.LINK)
                        JsonNull
                    }
                    "stop" -> {
                        val had = grants.isGranted(device, LinkAbility.LINK)
                        grants.stop(device, LinkAbility.LINK)
                        JsonPrimitive(had)
                    }
                    "offer" -> when (val r = prompt.offer(grants, device, step.str("name"), step.str("link"))) {
                        is OfferResult.Prompted -> {
                            id = r.offer.id
                            buildJsonObject {
                                put(
                                    "offer",
                                    buildJsonObject {
                                        put("text", r.offer.text)
                                        put("url", r.offer.url)
                                        put("look_alike_warning", r.offer.lookAlikeWarning)
                                        put("local_network_warning", r.offer.localNetworkWarning)
                                    },
                                )
                            }
                        }
                        is OfferResult.Refused -> buildJsonObject {
                            when (val e = r.error) {
                                OfferError.Busy -> put("error", "busy")
                                OfferError.NotGranted -> put("error", "not_granted")
                                OfferError.InvalidName -> put("error", "invalid_name")
                                is OfferError.InvalidLink -> {
                                    put("error", "invalid_link")
                                    put("link_error", e.error.rustName ?: "unsupported")
                                }
                            }
                        }
                    }
                    "decide" -> {
                        val target = ids[step.getValue("answers").jsonPrimitive.int]!!
                        val outcome = prompt.decide(grants, opener, target, step.bool("allow"))
                        JsonPrimitive(
                            when (outcome) {
                                LinkOutcome.Opened -> "opened"
                                is LinkOutcome.OpenFailed -> "open_failed"
                                LinkOutcome.Dismissed -> "dismissed"
                                LinkOutcome.Stale -> "stale"
                            },
                        )
                    }
                    "cancel" -> JsonPrimitive(prompt.cancel(ids[step.getValue("answers").jsonPrimitive.int]!!))
                    "end_session" -> {
                        prompt.endSession(device)
                        JsonNull
                    }
                    else -> error("unknown op in $at")
                }
                ids.add(id)
                assertEquals(step.getValue("result"), result, "$at: result")
                assertEquals(step.bool("pending"), prompt.isPending, "$at: pending")
                assertEquals(step.arr("opened").map { it.jsonPrimitive.content }, opener.opened, "$at: opened")
            }
        }
    }

    @Test
    fun error_names_are_rusts() {
        for (e in LinkError.entries) {
            if (e != LinkError.UNSUPPORTED) assertEquals(e, linkErrorOf(e.rustName!!))
        }
    }
}
