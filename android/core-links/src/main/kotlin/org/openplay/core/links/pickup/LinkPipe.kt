package org.openplay.core.links.pickup

import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.clipboard.RateLimit

/*
 * One end of the `link` data channel: `LinkPipe` in
 * crates/abilities/openplay-abilities/src/link.rs. One message is one link as
 * UTF-8 text, with nothing around it and no reply, so neither end is told
 * whether a link was shown, dropped or opened. Nothing here logs a link.
 */

/** Label of Pick Up's data channel, and its name in an ability message. */
val LINK_CHANNEL_LABEL: String = LinkAbility.LINK.wire

/** Longest message read on the channel: [MAX_LINK_CHARS] characters are never more than this in UTF-8. */
const val MAX_LINK_BYTES = MAX_LINK_CHARS * 4

/** Refused links in a row before the channel is closed for good. */
const val MAX_BAD_LINKS_IN_A_ROW = 3

/** Links in a row that a person dismissed before Pick Up is stopped, so that a device cannot keep a question up. */
const val MAX_DISMISSED_LINKS_IN_A_ROW = 3

/** Links in a row over the rate limit before the channel is closed. The device may ask again. */
const val MAX_LIMITED_LINKS_IN_A_ROW = 20

/** What a message on the channel led to. */
sealed interface LinkArrival {
    /** Show this to the person. */
    class Prompt(val offer: LinkOffer) : LinkArrival

    /** Another link waits for an answer. This one is dropped, and that is not the sender's fault. */
    data object Busy : LinkArrival

    /** Not a link that may be shown, with the reason. Never the link. */
    data class Refused(val reason: String) : LinkArrival

    /** Dropped: too many in a short time, or links were just stopped. */
    data object Dropped : LinkArrival

    /** Close the channel. After [MAX_BAD_LINKS_IN_A_ROW] the device is not to be asked about again in this session. */
    data class CloseChannel(val askAgain: Boolean) : LinkArrival
}

/** What [LinkPipe.send] did. */
sealed interface LinkSend {
    /** The one message that carries the link. The other end checks it again. */
    class Message(val bytes: ByteArray) : LinkSend {
        override fun toString() = "Message { .. }"
    }

    /** Not sent; [text] is for the person and never holds the link. */
    data class NotSent(val text: String) : LinkSend
}

/** 5 links in 10 seconds in each direction, on the caller's clock. */
class LinkPipe {
    private val outRate = RateLimit()
    private val inRate = RateLimit()
    private var badInARow = 0
    private var limitedInARow = 0

    fun send(grants: LinkGrants, deviceId: String, link: PickUpLink, now: Long): LinkSend = when {
        !grants.isGranted(deviceId, LinkAbility.LINK) -> LinkSend.NotSent("Links are not shared with that device.")
        !outRate.allow(now) -> LinkSend.NotSent("Too many links in a short time. Wait a few seconds.")
        else -> LinkSend.Message(link.url.toByteArray(StandardCharsets.UTF_8))
    }

    /** One message from the device. Every link goes through [LinkPrompt.offer], so none is shown before it is checked. */
    fun onMessage(
        prompt: LinkPrompt,
        grants: LinkGrants,
        deviceId: String,
        displayName: String,
        message: ByteArray,
        now: Long,
    ): LinkArrival {
        if (!inRate.allow(now)) {
            return if (++limitedInARow >= MAX_LIMITED_LINKS_IN_A_ROW) LinkArrival.CloseChannel(askAgain = true) else LinkArrival.Dropped
        }
        limitedInARow = 0
        val raw = if (message.size > MAX_LINK_BYTES) null else strictUtf8(message)
        val reason = if (raw == null) {
            (if (message.size > MAX_LINK_BYTES) LinkError.TOO_LONG else LinkError.MALFORMED).reason
        } else {
            when (val result = prompt.offer(grants, deviceId, displayName, raw)) {
                is OfferResult.Prompted -> {
                    badInARow = 0
                    return LinkArrival.Prompt(result.offer)
                }
                is OfferResult.Refused -> when (val error = result.error) {
                    OfferError.Busy -> return LinkArrival.Busy
                    OfferError.NotGranted -> return LinkArrival.Dropped
                    OfferError.InvalidName -> "the device's name is not acceptable"
                    is OfferError.InvalidLink -> error.error.reason
                }
            }
        }
        return if (++badInARow >= MAX_BAD_LINKS_IN_A_ROW) LinkArrival.CloseChannel(askAgain = false) else LinkArrival.Refused(reason)
    }

    private fun strictUtf8(bytes: ByteArray): String? = try {
        StandardCharsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes))
            .toString()
    } catch (_: CharacterCodingException) {
        null
    }
}
