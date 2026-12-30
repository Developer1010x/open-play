package org.openplay.core.links.pickup

import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkGrants
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName

/*
 * The one incoming link waiting for a person: `LinkPrompt` in
 * crates/abilities/openplay-abilities/src/link.rs. A grant of
 * [LinkAbility.LINK] lets a device *ask*; it never opens anything. Every link
 * gets its own prompt, even under an "always" grant. There is no timeout: the
 * exits are the person's decision, [LinkPrompt.cancel] and
 * [LinkPrompt.endSession]. Nothing here prints a link in `toString` or logs.
 *
 * Threading: call every method from one thread, as for the other drivers in
 * this module. [LinkOpener.openUrl] runs on that thread inside [LinkPrompt.decide].
 */

/** Opens a checked link on this device (an Intent on Android). Only [LinkPrompt.decide] calls it. */
fun interface LinkOpener {
    @Throws(LinkOpenException::class)
    fun openUrl(url: String)
}

/** The system did not open the link. The reason comes from the system, never the link. */
class LinkOpenException(val reason: String) : Exception(reason)

/** Names one pending link. A decision for any other id changes nothing. */
data class LinkPromptId internal constructor(private val value: Long)

/** What to put on screen for a pending link. */
class LinkOffer internal constructor(
    val id: LinkPromptId,
    /** "<name> (name chosen by the sender) wants to open <host>". */
    val text: String,
    /** The full host, as in [text], to show large. */
    val host: String,
    /** The full normalised link, to show under the text. */
    val url: String,
    /** The host has an `xn--` label: show a look-alike warning. */
    val lookAlikeWarning: Boolean,
    /** The host may reach this device or the local network: say so. */
    val localNetworkWarning: Boolean,
) {
    override fun toString() = "LinkOffer { .. }"
}

/** Why an incoming link got no prompt. */
sealed interface OfferError {
    /** Another link is waiting for an answer. It is never replaced. */
    data object Busy : OfferError

    /** The device has no [LinkAbility.LINK] grant. */
    data object NotGranted : OfferError

    /** The sender's name or device id fails `checkName`. */
    data object InvalidName : OfferError

    /** The link failed [validateLink]; [error] is its reason. */
    data class InvalidLink(val error: LinkError) : OfferError
}

/** What [LinkPrompt.offer] did. */
sealed interface OfferResult {
    /** The link passed every check and now waits for a person. */
    class Prompted(val offer: LinkOffer) : OfferResult

    /** No prompt; [error] says why. */
    data class Refused(val error: OfferError) : OfferResult
}

/** What a decision did. */
sealed interface LinkOutcome {
    /** The opener was called once with the link. */
    data object Opened : LinkOutcome

    /** Allowed, but the system did not open it. */
    data class OpenFailed(val reason: String) : LinkOutcome

    /** Denied, or the grant was stopped meanwhile. Nothing was opened. */
    data object Dismissed : LinkOutcome

    /** No such pending link (answered, cancelled or never existed). */
    data object Stale : LinkOutcome
}

/**
 * Holds the one incoming link that waits for a person's decision. The rules are in the comment at the top of this
 * file.
 */
class LinkPrompt {
    private class Pending(val id: LinkPromptId, val deviceId: String, val link: PickUpLink)

    private var pending: Pending? = null
    private var nextId = 0L

    /** True while a link waits for an answer. */
    val isPending: Boolean get() = pending != null

    /**
     * A device sends a link. In Rust's order: the device's grant, then Busy,
     * then the name and id, then the link. A hostile link is refused here,
     * before any prompt.
     */
    fun offer(grants: LinkGrants, deviceId: String, displayName: String, raw: String): OfferResult {
        if (!grants.isGranted(deviceId, LinkAbility.LINK)) return OfferResult.Refused(OfferError.NotGranted)
        if (pending != null) return OfferResult.Refused(OfferError.Busy)
        try {
            checkName("display_name", displayName)
            checkName("device_id", deviceId)
        } catch (_: ValidationException) {
            return OfferResult.Refused(OfferError.InvalidName)
        }
        val link = when (val check = validateLink(raw)) {
            is LinkCheck.Refused -> return OfferResult.Refused(OfferError.InvalidLink(check.error))
            is LinkCheck.Ok -> check.link
        }
        nextId++
        val id = LinkPromptId(nextId)
        pending = Pending(id, deviceId, link)
        return OfferResult.Prompted(
            LinkOffer(
                id = id,
                text = "$displayName (name chosen by the sender) wants to open ${link.displayHost}",
                host = link.displayHost,
                url = link.url,
                lookAlikeWarning = link.isIdn,
                localNetworkWarning = link.mayReachLocalNetwork,
            ),
        )
    }

    /**
     * The person answered. Allow opens the link once and forgets it. The grant
     * is checked again, so a Stop pressed meanwhile wins.
     */
    fun decide(grants: LinkGrants, opener: LinkOpener, id: LinkPromptId, allow: Boolean): LinkOutcome {
        val p = pending?.takeIf { it.id == id } ?: return LinkOutcome.Stale
        pending = null
        if (!allow || !grants.isGranted(p.deviceId, LinkAbility.LINK)) return LinkOutcome.Dismissed
        return try {
            opener.openUrl(p.link.url)
            LinkOutcome.Opened
        } catch (e: LinkOpenException) {
            LinkOutcome.OpenFailed(e.reason)
        }
    }

    /** The sender withdrew the link. True if it was the pending one. */
    fun cancel(id: LinkPromptId): Boolean {
        if (pending?.id != id) return false
        pending = null
        return true
    }

    /** The session with [deviceId] ended: its pending link goes. Another device's link stays. */
    fun endSession(deviceId: String) {
        if (pending?.deviceId == deviceId) pending = null
    }

    override fun toString() = "LinkPrompt { .. }"
}
