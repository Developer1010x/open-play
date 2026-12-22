package org.openplay.core.links.clipboard

import org.openplay.core.links.DataChannel
import org.openplay.core.links.Flush
import org.openplay.core.links.LinkClock
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.Outbox

/**
 * Whole items in a row that no honest device sends (not text, not UTF-8, too
 * large, empty, with control characters) before the channel is closed
 * (`MAX_BAD_ITEMS_IN_A_ROW`, openplay-receiver/src/net/clipboard.rs).
 */
const val MAX_BAD_ITEMS_IN_A_ROW: Int = 3

/**
 * Whole items in a row refused for a reason an honest device can run into
 * (rate limit, sharing just stopped) before the channel is closed
 * (`MAX_REFUSALS_IN_A_ROW`).
 */
const val MAX_REFUSALS_IN_A_ROW: Int = 20

/** Why a [ClipboardChannel] ended. */
enum class ClipboardEnded {
    /** The peer broke the protocol or kept sending what is not text. Do not ask it again this cast. */
    BROKE_THE_RULES,

    /** Too many items in a row were refused. The device may ask again. */
    TOO_MANY_REFUSED,

    /** The channel closed under us. */
    CLOSED_BY_PEER,
}

/**
 * Shared Clipboard over one [DataChannel]: a [ClipboardLink], an [Outbox] for a
 * busy channel, and the receiver's limits on refused items
 * (openplay-receiver/src/net/clipboard.rs, `run`). Call everything from one
 * thread; [attach] registers on the channel.
 */
class ClipboardChannel(
    private val channel: DataChannel,
    private val link: ClipboardLink,
    private val grants: LinkGrants,
    private val clock: LinkClock,
    /** Text that arrived and passed every check. Never log it. */
    private val onText: (String) -> Unit,
    /** The channel ended here, for this reason. */
    private val onEnded: (ClipboardEnded) -> Unit = {},
) {
    private val outbox = Outbox()
    private var badInARow = 0
    private var refusedInARow = 0
    var ended: ClipboardEnded? = null
        private set

    /** Starts delivery of the channel's messages to [onMessage]. */
    fun attach() {
        channel.setOnMessage { onMessage(it) }
    }

    /** The person pressed "send clipboard". */
    fun sendNow(item: ClipboardItem): Refused? = queue(link.sendNow(grants, item, clock.nowMs()))

    /** The local clipboard changed (only sends in [ClipboardMode.AUTO]). */
    fun localCopy(item: ClipboardItem): Refused? = queue(link.localCopy(grants, item, clock.nowMs()))

    /** Sends frames that waited for a busy channel. Call again shortly while it answers [Flush.BUSY]. */
    fun flush(): Flush {
        if (ended != null) return Flush.CLOSED
        val flush = outbox.flush(channel)
        if (flush == Flush.CLOSED) end(ClipboardEnded.CLOSED_BY_PEER, close = false)
        return flush
    }

    /** One message from the peer. */
    fun onMessage(frame: ByteArray): Arrived {
        if (ended != null) return Arrived.CloseChannel
        val arrived = link.onFrame(grants, frame, clock.nowMs())
        when (arrived) {
            is Arrived.Nothing -> {}
            is Arrived.Text -> {
                badInARow = 0
                refusedInARow = 0
                onText(arrived.text)
            }
            is Arrived.Refused -> {
                if (arrived.why in BAD) badInARow++
                refusedInARow++
                if (badInARow >= MAX_BAD_ITEMS_IN_A_ROW) {
                    end(ClipboardEnded.BROKE_THE_RULES, close = true)
                } else if (refusedInARow >= MAX_REFUSALS_IN_A_ROW) {
                    end(ClipboardEnded.TOO_MANY_REFUSED, close = true)
                }
            }
            is Arrived.CloseChannel -> end(ClipboardEnded.BROKE_THE_RULES, close = true)
        }
        return arrived
    }

    /** Stop here, or the session ended: drop a half item, close the channel. */
    fun stop() {
        if (ended == null) {
            link.endSession()
            channel.setOnMessage(null)
            channel.close()
        }
    }

    private fun queue(frames: SendFrames): Refused? = when (frames) {
        is SendFrames.Refusal -> frames.why
        is SendFrames.Frames -> {
            outbox.queue(frames.frames)
            flush()
            null
        }
    }

    private fun end(why: ClipboardEnded, close: Boolean) {
        if (ended != null) return
        ended = why
        link.endSession()
        channel.setOnMessage(null)
        if (close) channel.close()
        onEnded(why)
    }

    override fun toString(): String = "ClipboardChannel(ended: $ended)"

    private companion object {
        val BAD = setOf(Refused.NOT_TEXT, Refused.NOT_UTF8, Refused.TOO_LARGE, Refused.EMPTY, Refused.CONTROL_CHARACTERS)
    }
}
