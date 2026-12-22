package org.openplay.core.input

import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult

/**
 * Touch control's transport: an [InputSink] over the `input` data channel,
 * which the phone opens after the computer granted Input. Every event becomes
 * one [InputWire] message; when nothing has been sent for
 * [InputWire.HEARTBEAT_INTERVAL_MS], [tick] sends a heartbeat so the computer
 * knows the phone is still there (a heartbeat never keeps a key or button
 * down: the computer releases those after 2 s with no event).
 *
 * Messages wait in order while the channel is busy, but input that cannot go
 * promptly is worse than none: once [MAX_PENDING] messages wait, or the oldest
 * has waited over [MAX_WAIT_MS], everything waiting is dropped ([dropped]
 * counts it) and replaced by one release-all, so nothing stays held and old
 * moves are never replayed late. Order is kept; a release is never lost,
 * because release-all covers it.
 * When the channel closes, [onClosed] runs once: the app then calls
 * [TouchControl.channelLost], which releases locally.
 *
 * Call everything from one thread. Nothing here logs, and `toString` holds
 * no event.
 */
class InputChannel(
    private val channel: DataChannel,
    now: Long,
    private val onClosed: () -> Unit = {},
) : InputSink {
    private class Pending(val at: Long, val bytes: ByteArray)

    private val waiting = ArrayDeque<Pending>()
    private var lastSent = now

    /** Messages dropped (and replaced by a release-all) because the channel was too slow. */
    var dropped: Long = 0
        private set

    /** Events the wire cannot carry (a code above `u16`, a NaN): dropped, counted. */
    var refused: Long = 0
        private set

    var closed: Boolean = false
        private set

    /** The time [send] and [sendReleaseAll] use; [tick] sets it. */
    private var clock = now

    override fun send(input: OutboundInput) {
        when (val e = InputWire.encode(input)) {
            is InputWire.Encoded.Bytes -> queue(e.bytes)
            is InputWire.Encoded.Refused -> refused++
        }
    }

    /** Ask the computer to release everything held now (after Stop on the phone). */
    fun sendReleaseAll() = queue(InputWire.releaseAll())

    /** Call often (a frame timer): sends what waited and a heartbeat when one is due. */
    fun tick(now: Long) {
        clock = now
        if (closed) return
        if (waiting.isNotEmpty() && now - waiting.first().at > MAX_WAIT_MS) giveUpWaiting()
        if (waiting.isEmpty() && now - lastSent >= InputWire.HEARTBEAT_INTERVAL_MS) {
            queue(InputWire.heartbeat())
        } else {
            flush()
        }
    }

    /** Stop sending and close the channel. */
    fun close() {
        if (closed) return
        closed = true
        channel.setOnMessage(null)
        channel.close()
    }

    private fun queue(message: ByteArray) {
        if (closed) return
        val stale = waiting.isNotEmpty() && clock - waiting.first().at > MAX_WAIT_MS
        if (stale || waiting.size >= MAX_PENDING) giveUpWaiting()
        waiting.addLast(Pending(clock, message))
        lastSent = clock
        flush()
    }

    /** Drops everything waiting and puts one release-all in its place. */
    private fun giveUpWaiting() {
        dropped += waiting.size
        waiting.clear()
        waiting.addLast(Pending(clock, InputWire.releaseAll()))
    }

    private fun flush() {
        while (!closed) {
            val p = waiting.firstOrNull() ?: return
            when (channel.send(p.bytes)) {
                SendResult.SENT -> waiting.removeFirst()
                SendResult.BUSY -> return
                SendResult.CLOSED -> {
                    closed = true
                    waiting.clear()
                    channel.setOnMessage(null)
                    onClosed()
                }
            }
        }
    }

    override fun toString(): String = "InputChannel(closed=$closed, refused=$refused, dropped=$dropped)"

    companion object {
        /** Messages that may wait for a busy channel before they are given up. */
        const val MAX_PENDING: Int = 16

        /** How long the oldest may wait before everything waiting is given up. */
        const val MAX_WAIT_MS: Long = 500
    }
}
