package org.openplay.app.share

import java.nio.ByteBuffer
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import org.webrtc.DataChannel as RtcChannel

/**
 * core-links' [DataChannel] over one libwebrtc data channel of the share's
 * peer connection (the sending side's twin of core-media's adapter, kept here
 * so core-media is not touched).
 *
 * - [send] takes a message only while the channel is open and less than
 *   [MAX_BUFFERED_BYTES] wait to go out (the computer's own limit,
 *   `data_channel.rs`); otherwise [SendResult.BUSY] while it is still
 *   connecting or full, and [SendResult.CLOSED] once it is closing or closed.
 * - Messages from the computer are copied off libwebrtc's thread and handed to
 *   the listener on [owner], the one thread that drives the ability.
 * - [onClosed] runs once, on [owner], when the channel goes to closing or
 *   closed for any reason, including our own [close].
 *
 * Nothing here logs a message or its length.
 */
class ShareDataChannel(
    private val rtc: RtcChannel,
    private val owner: Executor,
    private val onClosed: (ShareDataChannel) -> Unit,
) : DataChannel {
    override val label: String = rtc.label()

    private val closed = AtomicBoolean(false)
    private val disposed = AtomicBoolean(false)

    @Volatile
    private var listener: ((ByteArray) -> Unit)? = null

    init {
        rtc.registerObserver(object : RtcChannel.Observer {
            override fun onBufferedAmountChange(previousAmount: Long) {}

            override fun onStateChange() {
                val state = try {
                    rtc.state()
                } catch (_: IllegalStateException) {
                    RtcChannel.State.CLOSED
                }
                if (state == RtcChannel.State.CLOSING || state == RtcChannel.State.CLOSED) gone()
            }

            override fun onMessage(buffer: RtcChannel.Buffer) {
                if (!buffer.binary || closed.get()) return
                val bytes = ByteArray(buffer.data.remaining())
                buffer.data.get(bytes)
                post { if (!closed.get()) listener?.invoke(bytes) }
            }
        })
    }

    override val isOpen: Boolean
        get() = !closed.get() && try {
            rtc.state() == RtcChannel.State.OPEN
        } catch (_: IllegalStateException) {
            false
        }

    override fun send(message: ByteArray): SendResult {
        if (closed.get()) return SendResult.CLOSED
        return try {
            when (rtc.state()) {
                RtcChannel.State.CONNECTING -> SendResult.BUSY
                RtcChannel.State.OPEN -> when {
                    rtc.bufferedAmount() + message.size > MAX_BUFFERED_BYTES -> SendResult.BUSY
                    rtc.send(RtcChannel.Buffer(ByteBuffer.wrap(message), true)) -> SendResult.SENT
                    else -> SendResult.CLOSED
                }
                else -> SendResult.CLOSED
            }
        } catch (_: IllegalStateException) {
            // Disposed under us.
            SendResult.CLOSED
        }
    }

    override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
        this.listener = listener
    }

    /** Closes the channel and frees it. Safe to call more than once, from any thread. */
    override fun close() {
        listener = null
        if (!disposed.compareAndSet(false, true)) return
        try {
            rtc.unregisterObserver()
            rtc.close()
            rtc.dispose()
        } catch (_: IllegalStateException) {
        }
        gone()
    }

    private fun gone() {
        if (!closed.compareAndSet(false, true)) return
        listener = null
        post { onClosed(this) }
    }

    private fun post(action: () -> Unit) {
        try {
            owner.execute(action)
        } catch (_: RejectedExecutionException) {
        }
    }

    override fun toString(): String = "ShareDataChannel(label=$label, closed=${closed.get()})"

    companion object {
        /** `MAX_BUFFERED_BYTES` in openplay-pipeline's data_channel.rs. */
        const val MAX_BUFFERED_BYTES: Long = 1024 * 1024
    }
}
