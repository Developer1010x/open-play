package org.openplay.core.notices

import org.openplay.core.links.DataChannel
import org.openplay.core.links.Flush
import org.openplay.core.links.SendResult

/**
 * Notice Sync's transport on the phone: what [NoticeSource] decides to send,
 * as [NoticeWire] messages on the `notices` data channel. The app opens the
 * channel after the computer granted Notices (and calls [NoticeSource.grant]),
 * then hands every [Outcome] to [deliver].
 *
 * Messages wait in order while the channel is busy, at most [MAX_PENDING]
 * (well below the computer's [NoticeWire.MAX_MESSAGES_PER_WINDOW]). A newer
 * post replaces a waiting post with the same id; a withdraw removes waiting
 * posts with its id (and is sent, in case an earlier post already went). When
 * the queue is full the oldest waiting post is dropped, else the oldest
 * message, and [dropped] counts it. When the channel closes, [onClosed] runs once and the source is revoked, so nothing
 * more is read for this computer. The computer never writes on this channel.
 *
 * Call everything from one thread. Nothing here logs.
 */
class NoticeChannel(
    private val channel: DataChannel,
    private val source: NoticeSource,
    private val onClosed: () -> Unit = {},
) {
    private class Pending(val id: String, val post: Boolean, val bytes: ByteArray)

    private val waiting = ArrayDeque<Pending>()

    var closed: Boolean = false
        private set

    /** Messages dropped because the queue was full. */
    var dropped: Long = 0
        private set

    /** Sends what [outcome] asks for. Returns how many messages were queued. */
    fun deliver(outcome: Outcome): Int {
        if (closed || outcome !is Outcome.Send) return 0
        var queued = 0
        for (m in outcome.messages) {
            val bytes = NoticeWire.encode(m) ?: continue
            when (m) {
                is NoticeMessage.Post -> enqueue(Pending(m.notice.id, true, bytes))
                is NoticeMessage.Withdraw -> {
                    waiting.removeAll { it.post && it.id == m.id }
                    if (waiting.none { !it.post && it.id == m.id }) enqueue(Pending(m.id, false, bytes))
                }
            }
            queued++
        }
        flush()
        return queued
    }

    private fun enqueue(p: Pending) {
        val i = if (p.post) waiting.indexOfFirst { it.post && it.id == p.id } else -1
        if (i >= 0) {
            waiting[i] = p
            return
        }
        if (waiting.size >= MAX_PENDING) {
            val oldestPost = waiting.indexOfFirst { it.post }
            waiting.removeAt(if (oldestPost >= 0) oldestPost else 0)
            dropped++
        }
        waiting.addLast(p)
    }

    /** Sends messages that waited for a busy channel. Call again shortly while it answers [Flush.BUSY]. */
    fun flush(): Flush {
        if (closed) return Flush.CLOSED
        while (true) {
            val p = waiting.firstOrNull() ?: return Flush.SENT
            when (channel.send(p.bytes)) {
                SendResult.SENT -> waiting.removeFirst()
                SendResult.BUSY -> return Flush.BUSY
                SendResult.CLOSED -> {
                    end(close = false)
                    return Flush.CLOSED
                }
            }
        }
    }

    /** The grant was stopped or the session ended here: close the channel. */
    fun close() = end(close = true)

    private fun end(close: Boolean) {
        if (closed) return
        closed = true
        waiting.clear()
        source.revoke()
        channel.setOnMessage(null)
        if (close) channel.close()
        onClosed()
    }

    override fun toString(): String = "NoticeChannel(closed=$closed, waiting=${waiting.size}, dropped=$dropped)"

    companion object {
        /** Messages that may wait for a busy channel; half the computer's per-second cap. */
        const val MAX_PENDING: Int = NoticeWire.MAX_MESSAGES_PER_WINDOW / 2
    }
}
