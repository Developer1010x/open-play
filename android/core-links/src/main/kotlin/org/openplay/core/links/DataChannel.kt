package org.openplay.core.links

import java.util.ArrayDeque

/**
 * One WebRTC data channel, as this module needs it: reliable, ordered, whole
 * messages. The app implements it over its WebRTC library; the tests use an
 * in-memory pair. Nothing here knows WebRTC.
 *
 * Threading: every driver in this module is called from one thread. The
 * listener set with [setOnMessage] is called by the implementation; if its
 * library calls back on its own thread, the app hands the message to the
 * thread that owns the driver.
 */
interface DataChannel {
    /** `clipboard`, `files` or `link`: the wire name of the ability. */
    val label: String

    /** Whether the channel is open now. A channel just made is not, until the peer answers. */
    val isOpen: Boolean get() = true

    /**
     * Hands one message to the channel. [SendResult.SENT] means it was taken,
     * in order; not that the peer has it. [SendResult.BUSY]: too much is
     * waiting to go out, send the same message again later.
     */
    fun send(message: ByteArray): SendResult

    /** Where each message from the peer goes; `null` stops delivery. */
    fun setOnMessage(listener: ((ByteArray) -> Unit)?)

    /** Closes the channel. Nothing more is sent or delivered. */
    fun close()
}

/** What [DataChannel.send] did. */
enum class SendResult { SENT, BUSY, CLOSED }

/** How far sending got (`Flush` in quick_send/channel.rs). */
enum class Flush {
    /** Everything there was to send has been handed to the channel. */
    SENT,

    /** The channel is busy. Frames are kept; call again shortly. */
    BUSY,

    /** The channel is gone. End the transfer. */
    CLOSED,
}

/**
 * The abilities this module checks grants for, with their wire names. Each runs
 * on a data channel whose label is that name.
 */
enum class LinkAbility(val wire: String) {
    CLIPBOARD("clipboard"),
    FILES("files"),
    LINK("link"),
}

/**
 * Whether a device holds a grant for an ability now (`Abilities::is_granted`).
 * Asked at every step that needs it, so a Stop pressed meanwhile wins.
 */
fun interface LinkGrants {
    fun isGranted(deviceId: String, ability: LinkAbility): Boolean
}

/** The time in milliseconds, from a clock the caller owns (`SystemClock.elapsedRealtime()` on Android). */
fun interface LinkClock {
    fun nowMs(): Long
}

/**
 * Time passed since [earlier], zero if the clock went backwards (`Millis::since`).
 * Both are read as unsigned, like Rust's `u64`.
 */
internal fun since(now: Long, earlier: Long): ULong {
    val n = now.toULong()
    val e = earlier.toULong()
    return if (n > e) n - e else 0uL
}

/**
 * Frames waiting for the channel, in order (`Outbox` in quick_send/channel.rs).
 * A frame the channel refuses stays first in line; none is dropped or reordered.
 */
class Outbox {
    private val waiting = ArrayDeque<ByteArray>()

    val isEmpty: Boolean get() = waiting.isEmpty()

    /** Adds frames to the end of the line. Nothing is sent until [flush]. */
    fun queue(frames: Iterable<ByteArray>) {
        frames.forEach { waiting.addLast(it) }
    }

    internal fun push(frame: ByteArray) {
        waiting.addLast(frame)
    }

    /** Sends what is waiting, oldest first, and stops at the first frame the channel does not take. */
    fun flush(channel: DataChannel): Flush {
        while (true) {
            val frame = waiting.peekFirst() ?: return Flush.SENT
            when (channel.send(frame)) {
                SendResult.SENT -> waiting.removeFirst()
                SendResult.BUSY -> return Flush.BUSY
                SendResult.CLOSED -> return Flush.CLOSED
            }
        }
    }

    // By hand: the frames hold text, file names and file bytes.
    override fun toString(): String = "Outbox(frames: ${waiting.size})"
}

internal fun hexOf(bytes: ByteArray): String = buildString(bytes.size * 2) {
    for (b in bytes) {
        append("0123456789abcdef"[(b.toInt() shr 4) and 0xF])
        append("0123456789abcdef"[b.toInt() and 0xF])
    }
}
