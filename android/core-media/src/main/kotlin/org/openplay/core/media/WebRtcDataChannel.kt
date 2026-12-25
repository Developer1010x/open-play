package org.openplay.core.media

import java.nio.ByteBuffer
import java.util.ArrayDeque
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult

/**
 * A data channel the sender opened and [ReceiverMedia]'s accept rule kept,
 * as core-links' [DataChannel], with the limits of
 * `crates/media/openplay-pipeline/src/data_channel.rs`:
 *
 * - [send] answers [SendResult.BUSY] while more than [MAX_BUFFERED_BYTES]
 *   would wait to go out (`over_buffer_limit`), and [SendResult.CLOSED] for a
 *   message over [MAX_DATA_MESSAGE_BYTES] or a channel that is not open.
 * - A message from the peer over [MAX_DATA_MESSAGE_BYTES] closes the channel.
 * - Messages not yet read are held up to [MAX_QUEUED_BYTES], each counted as
 *   its length plus 64 bytes; past that the peer sends faster than the app
 *   reads, and the channel is closed. Messages that arrive before [setOnMessage]
 *   wait (within that budget), as Rust's event stream does.
 *
 * Messages and the close are handed to [deliver], the one thread that owns the
 * core-links driver. Message contents are never logged.
 */
class WebRtcDataChannel internal constructor(
    private val inner: org.webrtc.DataChannel,
    override val label: String,
    private val deliver: Executor,
    private val log: (String) -> Unit,
    /** The label is free again: called once, on close or dispose. */
    private val onGone: (WebRtcDataChannel) -> Unit,
) : DataChannel {
    private val lock = Any()
    private var disposed = false
    private val closed = AtomicBoolean(false)

    /** Closed or freed here: what has not been delivered yet is dropped. A close by the peer delivers it first. */
    private val dropping = AtomicBoolean(false)
    private val gone = AtomicBoolean(false)
    private val queued = AtomicLong(0)

    // Touched only on the deliver thread.
    private var listener: ((ByteArray) -> Unit)? = null
    private var listening = false
    private val early = ArrayDeque<ByteArray>()
    private var onClosed: (() -> Unit)? = null
    private var closedTold = false

    internal val observer = object : org.webrtc.DataChannel.Observer {
        override fun onBufferedAmountChange(previousAmount: Long) {}

        override fun onStateChange() {
            val state = synchronized(lock) { if (disposed) null else inner.state() }
            if (state == org.webrtc.DataChannel.State.CLOSED) ended()
        }

        override fun onMessage(buffer: org.webrtc.DataChannel.Buffer) {
            if (closed.get()) return
            val size = buffer.data.remaining()
            if (size > MAX_DATA_MESSAGE_BYTES) {
                log("data channel message over the size limit; closing it")
                close()
                return
            }
            val cost = size.toLong() + QUEUED_MESSAGE_OVERHEAD_BYTES
            if (queued.addAndGet(cost) > MAX_QUEUED_BYTES) {
                log("data channel peer sends faster than it is read; closing it")
                close()
                return
            }
            // The buffer is libwebrtc's and valid only during this call.
            val bytes = ByteArray(size).also { buffer.data.get(it) }
            post {
                queued.addAndGet(-cost)
                if (dropping.get() || closedTold) return@post
                val l = listener
                when {
                    l != null -> l(bytes)
                    !listening -> early.addLast(bytes)
                    else -> {} // delivery was stopped: dropped
                }
            }
        }
    }

    /** Bytes handed to [send] that have not left this device yet. */
    val bufferedBytes: Long
        get() = synchronized(lock) { if (disposed) 0 else inner.bufferedAmount() }

    override fun send(message: ByteArray): SendResult {
        if (message.size > MAX_DATA_MESSAGE_BYTES) return SendResult.CLOSED
        synchronized(lock) {
            if (disposed || closed.get() || inner.state() != org.webrtc.DataChannel.State.OPEN) return SendResult.CLOSED
            if (overBufferLimit(inner.bufferedAmount(), message.size)) return SendResult.BUSY
            val sent = inner.send(org.webrtc.DataChannel.Buffer(ByteBuffer.wrap(message), true))
            return if (sent) SendResult.SENT else SendResult.CLOSED
        }
    }

    /** On the deliver thread, as core-links' drivers call it. */
    override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
        this.listener = listener
        if (listener == null) {
            if (listening) early.clear()
            listening = true
            return
        }
        listening = true
        while (!dropping.get()) {
            val next = early.pollFirst() ?: break
            listener(next)
        }
        early.clear()
    }

    /**
     * Where to hear that the channel closed, by either end or with the media:
     * called once, on the deliver thread, after every message that came before.
     * Set it on the deliver thread.
     */
    fun setOnClosed(listener: (() -> Unit)?) {
        onClosed = listener
        if (closed.get() && listener != null && !closedTold) post { tellClosed() }
    }

    /** Delivery stopped from the start: every message is dropped (the base channel). */
    internal fun setOnMessageDiscarding() = post { setOnMessage(null) }

    override fun close() {
        dropping.set(true)
        if (!closed.compareAndSet(false, true)) return
        synchronized(lock) { if (!disposed) inner.close() }
        ended()
    }

    /** Frees libwebrtc's channel; called by [ReceiverMedia.close] on its thread. */
    internal fun dispose() {
        dropping.set(true)
        closed.set(true)
        synchronized(lock) {
            if (disposed) return@synchronized
            disposed = true
            inner.unregisterObserver()
            inner.close()
            inner.dispose()
        }
        ended()
    }

    private fun ended() {
        closed.set(true)
        if (gone.compareAndSet(false, true)) {
            onGone(this)
            post { tellClosed() }
        }
    }

    private fun tellClosed() {
        if (closedTold) return
        val l = onClosed ?: return
        closedTold = true
        listener = null
        early.clear()
        l()
    }

    private fun post(action: () -> Unit) {
        try {
            deliver.execute(action)
        } catch (_: RejectedExecutionException) {
            // The app's thread is gone; so is the driver.
        }
    }

    override fun toString() = "WebRtcDataChannel(label: $label)"

    companion object {
        /** `MAX_DATA_MESSAGE_BYTES`: the largest message, both ways. */
        const val MAX_DATA_MESSAGE_BYTES = 16 * 1024

        /** `MAX_QUEUED_BYTES`: unread messages held for one channel. */
        const val MAX_QUEUED_BYTES = 1024L * 1024

        /** `QUEUED_MESSAGE_OVERHEAD_BYTES`: what each unread message counts besides its bytes. */
        const val QUEUED_MESSAGE_OVERHEAD_BYTES = 64L

        /** `MAX_BUFFERED_BYTES`: past this, [send] answers busy. */
        const val MAX_BUFFERED_BYTES = 1024L * 1024

        /** `BASE_CHANNEL_LABEL`: the sender's channel that only keeps a data section in the offer. */
        const val BASE_CHANNEL_LABEL = "openplay"

        /** `MAX_LABEL_BYTES`. */
        const val MAX_LABEL_BYTES = 32

        /** `over_buffer_limit`. */
        fun overBufferLimit(buffered: Long, len: Int): Boolean {
            val total = buffered + len
            return total < 0 || total > MAX_BUFFERED_BYTES
        }

        /** `valid_label`: `a-z`, `0-9` and `_`, starting with a letter, at most [MAX_LABEL_BYTES] bytes. */
        fun validLabel(label: String): Boolean =
            label.length in 1..MAX_LABEL_BYTES &&
                label[0] in 'a'..'z' &&
                label.all { it in 'a'..'z' || it in '0'..'9' || it == '_' }
    }
}
