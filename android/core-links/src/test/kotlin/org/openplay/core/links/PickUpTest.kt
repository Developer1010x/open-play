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
