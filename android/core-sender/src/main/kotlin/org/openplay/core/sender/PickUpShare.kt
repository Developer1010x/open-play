package org.openplay.core.sender

import java.util.concurrent.atomic.AtomicLong
import org.openplay.core.links.DataChannel
import org.openplay.core.links.Flush
import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkClock
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.Outbox
import org.openplay.core.links.pickup.LINK_CHANNEL_LABEL
import org.openplay.core.links.pickup.LinkArrival
import org.openplay.core.links.pickup.LinkCheck
import org.openplay.core.links.pickup.LinkOffer
import org.openplay.core.links.pickup.LinkOpener
import org.openplay.core.links.pickup.LinkOutcome
import org.openplay.core.links.pickup.LinkPipe
import org.openplay.core.links.pickup.LinkPrompt
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.links.pickup.LinkSend
import org.openplay.core.links.pickup.MAX_DISMISSED_LINKS_IN_A_ROW
import org.openplay.core.links.pickup.validateLink
import org.openplay.core.protocol.AbilityDenyReason

/**
 * Pick Up (#197) while this phone shares its screen: the port of
 * crates/apps/openplay-sender/src/casting/openplay/link.rs over [AbilityClient].
 *
 * Pressing "Pick Up" is this side's yes. The computer's user is asked, and only
 * after the grant is the `link` channel opened; it then carries one link per
 * message both ways. A link from the computer is checked and waits for Open or
 * Dismiss; one is sent only by [send], from a press. Nothing times out into a
 * yes. No link is logged or kept after it is answered or Pick Up ends.
 *
 * Call everything from one thread.
 */
class PickUpShare(
    private val clock: LinkClock,
    private val opener: LinkOpener,
    /** [AbilityClient.ask] for `link`. */
    private val ask: () -> AbilityClient.AskResult,
    /** [AbilityClient.stop] for `link`; [ended] follows from the client's listener. */
    private val giveUp: () -> Unit,
    private val onChange: (View) -> Unit,
) {
    /** Off, waiting for the computer's answer, waiting for the channel to open, or on. */
    enum class Phase { OFF, ASKING, OPENING, ON }

    /** What the screen draws. */
    data class View(
        val phase: Phase = Phase.OFF,
        /** Why it is off, or empty. */
        val status: String = "",
        /** The computer's link that waits for Open or Dismiss. */
        val offer: LinkOffer? = null,
        /** The last thing worth telling the person. Never a link. */
        val note: String? = null,
        /** Names [offer] among all shares: the prompt's ids start again with each one. */
        val question: Any? = null,
    )

    private val serial = SHARES.incrementAndGet()

    var view = View()
        private set

    private var channel: DataChannel? = null
    private var pipe = LinkPipe()
    private var outbox = Outbox()
    private val prompt = LinkPrompt()
    private var dismissed = 0

    /** A press that waits out the quiet time after a stop. */
    private var askLater = false

    /** When this side last told the computer "stop". */
    private var stoppedAt: Long? = null

    /** The reason to show when the end that was asked for comes. */
    private var endReason: String? = null

    /** When the channel was made; [OPEN_WAIT_MS] later it must be open. */
    private var openingSince = 0L

    private val grants = LinkGrants { _, a -> a == LinkAbility.LINK && view.phase == Phase.ON }

    /** "Pick Up" was pressed. */
    fun start() {
        if (view.phase != Phase.OFF) return
        show(View(Phase.ASKING))
        askLater = true
        askWhenQuiet()
    }

    /** Cancel or Stop was pressed. */
    fun stop() {
        if (view.phase == Phase.OFF) return
        if (askLater) {
            askLater = false
            show(View())
        } else {
            endReason = ""
            giveUp()
        }
    }

    /** The computer granted `link` and the channel was made. */
    fun opened(channel: DataChannel) {
        if (view.phase != Phase.ASKING) return
        this.channel = channel
        pipe = LinkPipe()
        outbox = Outbox()
        dismissed = 0
        openingSince = clock.nowMs()
        show(View(Phase.OPENING))
        channel.setOnMessage { if (this.channel === channel) onMessage(it) }
        if (channel.isOpen) show(View(Phase.ON))
    }

    /** The computer said no. */
    fun denied(reason: AbilityDenyReason) {
        forget()
        show(
            View(
                status = when (reason) {
                    AbilityDenyReason.DENIED -> "Pick Up was not allowed on the computer."
                    AbilityDenyReason.BUSY -> "The computer is busy with another question. Try again shortly."
                    AbilityDenyReason.UNSUPPORTED -> "The computer cannot use Pick Up."
                    AbilityDenyReason.OTHER -> "The computer did not allow Pick Up."
                },
            ),
        )
    }

    /** It ended: [byComputer] by its `stop`, else by this side or the channel closing. */
    fun ended(byComputer: Boolean) {
        if (!byComputer) stoppedAt = clock.nowMs()
        val why = endReason ?: when {
            byComputer -> "The computer turned Pick Up off."
            view.phase == Phase.ASKING || view.phase == Phase.OPENING -> "Could not open a connection for links."
            else -> "The connection for links closed."
        }
        forget()
        show(View(status = why))
    }

    /** "Send link" was pressed with [typed] in the box. Only the checked, normalised link is sent. */
    fun send(typed: String) {
        if (view.phase != Phase.ON) return
        val note = when (val check = validateLink(typed.trim())) {
            is LinkCheck.Refused -> "This cannot be sent: ${check.error.reason}."
            is LinkCheck.Ok -> when (val sent = pipe.send(grants, COMPUTER, check.link, clock.nowMs())) {
                is LinkSend.NotSent -> sent.text
                is LinkSend.Message -> {
                    outbox.queue(listOf(sent.bytes))
                    "Link sent. It opens on the computer only if someone presses Open there."
                }
            }
        }
        show(view.copy(note = note))
        flush()
    }

    /** Open or Dismiss was pressed on the link named [id]. */
    fun decide(id: LinkPromptId, open: Boolean) {
        if (view.offer?.id != id) return
        show(view.copy(offer = null, question = null))
        val outcome = prompt.decide(grants, opener, id, open)
        if (outcome == LinkOutcome.Stale) return
        if (outcome is LinkOutcome.OpenFailed) show(view.copy(note = "The link could not be opened: ${outcome.reason}."))
        dismissed = if (open) 0 else dismissed + 1
        if (dismissed >= MAX_DISMISSED_LINKS_IN_A_ROW) {
            endReason = "Pick Up is off: too many links were dismissed."
            giveUp()
        }
    }

    /** Every few milliseconds: a waiting request goes, and a busy channel is retried. */
    fun tick() {
        if (askLater) askWhenQuiet()
        if (view.phase == Phase.OPENING) {
            if (channel?.isOpen == true) {
                show(View(Phase.ON))
            } else if (clock.nowMs() - openingSince >= OPEN_WAIT_MS) {
                endReason = "The connection for links did not open. Try again."
                giveUp()
            }
        }
        flush()
    }

    private fun askWhenQuiet() {
        val since = stoppedAt
        if (since != null && clock.nowMs() - since < QUIET_AFTER_STOP_MS) return
        askLater = false
        val why = when (ask()) {
            AbilityClient.AskResult.SENT, AbilityClient.AskResult.ALREADY -> return
            AbilityClient.AskResult.NO_DATA_CHANNELS -> "This computer cannot use Pick Up in this share."
            AbilityClient.AskResult.UNKNOWN_KIND, AbilityClient.AskResult.ENDED -> "Could not reach the computer. Try again."
        }
        show(View(status = why))
    }

    private fun onMessage(message: ByteArray) {
        // A message is proof that the channel is open.
        if (view.phase == Phase.OPENING) show(View(Phase.ON))
        if (view.phase != Phase.ON) return
        when (val arrival = pipe.onMessage(prompt, grants, COMPUTER, COMPUTER, message, clock.nowMs())) {
            is LinkArrival.Prompt -> show(view.copy(offer = arrival.offer, question = serial to arrival.offer.id))
            LinkArrival.Busy -> show(view.copy(note = "Another link was not shown: one is waiting already."))
            is LinkArrival.Refused -> show(view.copy(note = "A link from the computer was refused: ${arrival.reason}."))
            LinkArrival.Dropped -> {}
            is LinkArrival.CloseChannel -> {
                endReason = "The computer sent too many links that cannot be shown."
                giveUp()
            }
        }
    }

    private fun flush() {
        val c = channel ?: return
        if (outbox.flush(c) == Flush.CLOSED) {
            endReason = "The connection for links closed."
            giveUp()
        }
    }

    /** This side's yes goes, and with it a link that waits or has not left. */
    private fun forget() {
        channel?.setOnMessage(null)
        channel = null
        outbox = Outbox()
        askLater = false
        endReason = null
        prompt.endSession(COMPUTER)
    }

    private fun show(next: View) {
        view = next
        onChange(next)
    }

    override fun toString(): String = "PickUpShare(${view.phase})"

    companion object {
        private val SHARES = AtomicLong()

        /** The kind to give [AbilityClient]. */
        const val KIND = "link"

        /** The name the computer's link is kept under, as in link.rs. */
        private const val COMPUTER = "receiver"

        /** link.rs waits this long for a new channel to open. */
        const val OPEN_WAIT_MS = 15_000L

        /** `QUIET_AFTER_STOP`: an answer to a withdrawn request is not taken as the answer to a new one. */
        const val QUIET_AFTER_STOP_MS = 2_000L

        /** `ENDING_WAIT`: after the computer's stop it closes the channel; this side waits before it does. */
        const val ENDING_WAIT_MS = 3_000L

        init {
            check(KIND == LINK_CHANNEL_LABEL)
        }
    }
}
