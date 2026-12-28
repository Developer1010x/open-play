package org.openplay.core.links.files

import org.openplay.core.links.DataChannel
import org.openplay.core.links.Flush
import org.openplay.core.links.LinkClock
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.Outbox

/**
 * Sends everything the sender has to send right now (`Outbox::pump_sender`).
 * Takes one frame at a time from the sender, so at most one frame waits here
 * and the sender's window still holds. Call it when the transfer starts,
 * after every frame given to [Sender.onFrame], and again shortly whenever it
 * answered [Flush.BUSY]. Throws [SourceChangedException] when a file changed;
 * the sender has made a `cancel` frame: keep calling until the outbox is empty.
 */
fun Outbox.pumpSender(sender: Sender, channel: DataChannel): Flush {
    var changed: SourceChangedException? = null
    val flush: Flush
    while (true) {
        val f = flush(channel)
        if (f != Flush.SENT) {
            flush = f
            break
        }
        val frame = try {
            sender.nextFrame()
        } catch (e: SourceChangedException) {
            // The cancel frame comes out of the next call.
            changed = e
            continue
        }
        if (frame == null) {
            flush = Flush.SENT
            break
        }
        push(frame)
    }
    changed?.let { throw it }
    return flush
}

/** Sends everything the receiver wants sent back (`Outbox::flush_receiver`). */
fun Outbox.flushReceiver(receiver: Receiver, channel: DataChannel): Flush {
    queue(receiver.takeOutgoing())
    return flush(channel)
}

/**
 * The sending end of Quick Send over one `files` [DataChannel]. Call [start]
 * once the channel is open, and [retry] shortly whenever a call answered
 * [Flush.BUSY]. Everything from one thread.
 */
class FilesSendChannel(
    private val channel: DataChannel,
    private val sender: Sender,
    private val onEvent: (SenderEvent) -> Unit = {},
) {
    private val outbox = Outbox()

    /** A file changed while it was being sent; the transfer was cancelled. */
    var sourceChanged: Boolean = false
        private set

    /** Makes this the channel's message listener. */
    fun attach() {
        channel.setOnMessage { onMessage(it) }
    }

    /** Sends the first frames. Call once the channel is open. */
    fun start(): Flush = pump()

    /** Sends what is still waiting, after a [Flush.BUSY]. */
    fun retry(): Flush = pump()

    /**
     * One frame from the receiver: the sender is told, what follows is sent or the channel is closed, and the
     * event is reported.
     */
    fun onMessage(message: ByteArray): SenderEvent {
        val event = sender.onFrame(message)
        if (event == SenderEvent.CloseChannel) {
            channel.setOnMessage(null)
            channel.close()
        } else {
            pump()
        }
        onEvent(event)
        return event
    }

    /** The person here pressed Cancel: `cancel` goes out, then nothing. */
    fun cancel(): Flush {
        sender.cancel()
        return pump()
    }

    private fun pump(): Flush = try {
        outbox.pumpSender(sender, channel)
    } catch (_: SourceChangedException) {
        sourceChanged = true
        outbox.flush(channel)
    }

    val isOver: Boolean get() = sender.isOver && outbox.isEmpty

    override fun toString() = "FilesSendChannel { .. }"
}

/**
 * The receiving end of Quick Send over one `files` [DataChannel]: the
 * [Receiver], the rules and the grants, and the time from [clock]. Call
 * [tick] every 200 ms or so (receiver files.rs `TICK`), and [retry] shortly
 * whenever a call answered [Flush.BUSY]. Everything from one thread.
 */
class FilesReceiveChannel(
    private val channel: DataChannel,
    private val receiver: Receiver,
    private val rules: QuickSend,
    private val grants: LinkGrants,
    private val clock: LinkClock,
    /** Every event, an offer to show included. Never log an offer's names. */
    private val onEvent: (ReceiverEvent) -> Unit = {},
) {
    private val outbox = Outbox()

    /** Makes this the channel's message listener. */
    fun attach() {
        channel.setOnMessage { onMessage(it) }
    }

    /** One frame from the sender, handled at the time [clock] gives. */
    fun onMessage(message: ByteArray): ReceiverEvent =
        handle(receiver.onFrame(rules, grants, message, clock.nowMs()))

    /** A person answered the offer. */
    fun decide(allow: Boolean): ReceiverEvent = handle(receiver.decide(rules, grants, allow, clock.nowMs()))

    /** Time passed: a transfer with no byte for too long fails (`fail: stalled`). */
    fun tick(): ReceiverEvent = handle(receiver.tick(rules, clock.nowMs()))

    /** The person here pressed Cancel. */
    fun cancel(): Flush {
        receiver.cancel(rules)
        return outbox.flushReceiver(receiver, channel)
    }

    /** The channel or session is gone, or Stop was pressed: clean up, send nothing. */
    fun end() {
        receiver.end(rules)
        channel.setOnMessage(null)
    }

    /** Sends what is still waiting, after a [Flush.BUSY]. */
    fun retry(): Flush = outbox.flushReceiver(receiver, channel)

    private fun handle(event: ReceiverEvent): ReceiverEvent {
        if (event == ReceiverEvent.CloseChannel) {
            channel.setOnMessage(null)
            channel.close()
        } else {
            outbox.flushReceiver(receiver, channel)
        }
        onEvent(event)
        return event
    }

    override fun toString() = "FilesReceiveChannel { .. }"
}
