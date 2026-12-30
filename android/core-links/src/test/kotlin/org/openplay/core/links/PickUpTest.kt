package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.pickup.LinkCheck
import org.openplay.core.links.pickup.LinkError
import org.openplay.core.links.pickup.LinkOpenException
import org.openplay.core.links.pickup.LinkOutcome
import org.openplay.core.links.pickup.LinkPrompt
import org.openplay.core.links.pickup.OfferError
import org.openplay.core.links.pickup.OfferResult
import org.openplay.core.links.pickup.validateLink

/** Pick Up behaviour the shared vectors do not reach. */
class PickUpTest {
    private fun refused(raw: String) = (validateLink(raw) as LinkCheck.Refused).error

    @Test
    fun hostile_schemes_are_refused() {
        for (raw in listOf("javascript:alert(1)", "JavaScript:alert(1)", "data:text/html,x", "file:///etc/passwd", "intent://x#Intent;end")) {
            assertEquals(LinkError.SCHEME, refused(raw), raw)
        }
    }

    @Test
    fun a_lone_surrogate_is_hidden_but_an_emoji_is_only_unsupported() {
        assertEquals(LinkError.HIDDEN_CHARACTER, refused("https://example.org/\uD800"))
        assertEquals(LinkError.HIDDEN_CHARACTER, refused("https://example.org/\uDC00x"))
        assertEquals(LinkError.UNSUPPORTED, refused("https://example.org/\uD83D\uDE00"))
    }

    @Test
    fun a_hostile_link_gets_no_prompt_and_opens_nothing() {
        val grants = FakeGrants("dev" to LinkAbility.LINK)
        val prompt = LinkPrompt()
        val r = prompt.offer(grants, "dev", "Laptop", "javascript:alert(1)")
        assertEquals(OfferResult.Refused(OfferError.InvalidLink(LinkError.SCHEME)), r)
        assertFalse(prompt.isPending)
    }

    @Test
    fun a_failed_open_is_reported_and_forgotten() {
        val grants = FakeGrants("dev" to LinkAbility.LINK)
        val prompt = LinkPrompt()
        val offer = (prompt.offer(grants, "dev", "Laptop", "https://example.org/") as OfferResult.Prompted).offer
        val outcome = prompt.decide(grants, { throw LinkOpenException("no browser") }, offer.id, true)
        assertEquals(LinkOutcome.OpenFailed("no browser"), outcome)
        assertFalse(prompt.isPending)
    }

    @Test
    fun a_host_name_over_253_characters_is_refused() {
        val label = "a".repeat(63)
        val longest = "$label.$label.$label.${"a".repeat(61)}"
        assertEquals(253, longest.length)
        assertTrue(validateLink("https://$longest/") is LinkCheck.Ok)
        assertTrue(validateLink("https://$longest:8443/") is LinkCheck.Ok, "the port is not the host")
        assertEquals(LinkError.TOO_LONG, refused("https://a$longest/"))
        // As in Rust, a user name is reported before the length of the host.
        assertEquals(LinkError.USERINFO, refused("https://me@a$longest/"))
    }

    @Test
    fun the_prompt_warns_for_more_ways_to_the_local_network() {
        fun warns(raw: String): Boolean {
            val grants = FakeGrants("dev" to LinkAbility.LINK)
            val result = LinkPrompt().offer(grants, "dev", "Laptop", raw)
            return (result as OfferResult.Prompted).offer.localNetworkWarning
        }
        for (raw in listOf(
            "https://router/", "https://intranet:8080/a", "http://100.64.0.1/", "http://100.127.255.255/",
            "http://[::ffff:c0a8:101]/", "http://[::ffff:7f00:1]/", "http://[::ffff:6440:1]/", "http://192.168.1.1/",
        )) {
            assertTrue(warns(raw), raw)
        }
        for (raw in listOf("https://example.org/", "http://100.63.255.255/", "http://100.128.0.1/", "http://[::ffff:808:808]/", "http://8.8.8.8/")) {
            assertFalse(warns(raw), raw)
        }
    }

    @Test
    fun a_clipboard_or_files_grant_is_not_a_link_grant() {
        val grants = FakeGrants("dev" to LinkAbility.CLIPBOARD, "dev" to LinkAbility.FILES)
        assertEquals(
            OfferResult.Refused(OfferError.NotGranted),
            LinkPrompt().offer(grants, "dev", "Laptop", "https://example.org/"),
        )
    }

    @Test
    fun nothing_prints_the_link() {
        val grants = FakeGrants("dev" to LinkAbility.LINK)
        val prompt = LinkPrompt()
        val secret = "https://example.org/secret-token"
        val offered = prompt.offer(grants, "dev", "Laptop", secret) as OfferResult.Prompted
        val ok = validateLink(secret) as LinkCheck.Ok
        for (text in listOf(offered.offer.toString(), ok.toString(), ok.link.toString(), prompt.toString())) {
            assertTrue("secret" !in text, text)
        }
    }
}
