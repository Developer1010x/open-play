package org.openplay.core.links.clipboard

import org.openplay.core.links.JsonException
import org.openplay.core.links.JsonValue
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.StrictJson
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets

/** The label of the data channel copied text travels on. */
const val CLIPBOARD_CHANNEL_LABEL: String = "clipboard"

/** The largest frame: one data channel message. */
internal const val CLIPBOARD_MAX_FRAME_BYTES = 16 * 1024

/** The most text bytes in one data frame. */
internal const val CLIPBOARD_MAX_DATA_BYTES = CLIPBOARD_MAX_FRAME_BYTES - 1
private const val START: Byte = 0x01
private const val DATA: Byte = 0x02
private const val VERSION = 1uL
private const val TEXT_MIME = "text/plain;charset=utf-8"

/** What a frame from the peer led to (`Arrived` in clipboard/link.rs). */
sealed class Arrived {
    /** Part of an item; nothing to do yet. */
    object Nothing : Arrived() {
        override fun toString() = "Nothing"
    }

    /** A whole item passed every check. Write it to the clipboard. toString shows the length only. */
    class Text internal constructor(val text: String) : Arrived() {
        override fun toString(): String = "Text(${text.toByteArray(StandardCharsets.UTF_8).size} bytes)"
        override fun equals(other: Any?): Boolean = other is Text && other.text == text
        override fun hashCode(): Int = text.hashCode()
    }

    /** A whole item arrived and was not accepted. It is dropped; the channel stays open. */
    data class Refused(val why: org.openplay.core.links.clipboard.Refused) : Arrived()

    /** Not this protocol. Close the channel. */
    object CloseChannel : Arrived() {
        override fun toString() = "CloseChannel"
    }
}

/** The frames to send for one item, or why it may not leave. */
sealed class SendFrames {
    /** The frames for one item, in sending order. Its toString shows only how many. */
    class Frames internal constructor(val frames: List<ByteArray>) : SendFrames() {
        override fun toString(): String = "Frames(${frames.size})"
    }

    /** The item may not leave; [why] is the reason. */
    data class Refusal(val why: Refused) : SendFrames()
}

/**
 * One end of the `clipboard` channel with one device (`ClipboardLink`). One
 * item on the wire is a start frame, byte `0x01` then
 * `{"t":"text","v":1,"bytes":N}`, then data frames, byte `0x02` then up to
 * 16383 bytes, until `N` bytes have come. A peer that sends anything else is
 * not speaking this protocol: [onFrame] answers [Arrived.CloseChannel].
 */
class ClipboardLink(private val deviceId: String, mode: ClipboardMode) {
    private val rules = SharedClipboard().also { it.mode = mode }
    private var expected = -1
    private var partial: ByteArrayOutputStream? = null

    var mode: ClipboardMode
        get() = rules.mode
        set(value) {
            rules.mode = value
        }

    /** The local clipboard changed. In [ClipboardMode.AUTO] this gives the frames to send, if the text may leave. */
    fun localCopy(grants: LinkGrants, item: ClipboardItem, now: Long): SendFrames =
        framesOf(rules.onLocalCopy(grants, deviceId, item, now))

    /** The person pressed "send clipboard". A secret is still refused. */
    fun sendNow(grants: LinkGrants, item: ClipboardItem, now: Long): SendFrames =
        framesOf(rules.sendNow(grants, deviceId, item, now))

    /** One message arrived on the channel. */
    fun onFrame(grants: LinkGrants, frame: ByteArray, now: Long): Arrived {
        if (frame.isEmpty() || frame.size > CLIPBOARD_MAX_FRAME_BYTES) return broken()
        when (frame[0]) {
            START -> {
                val bytes = readStart(frame) ?: return broken()
                // A start inside an item, a zero or too large an item.
                if (partial != null || bytes == 0uL || bytes > MAX_CLIPBOARD_BYTES.toULong()) return broken()
                expected = bytes.toInt()
                partial = ByteArrayOutputStream(expected)
                return Arrived.Nothing
            }
            DATA -> {
                val part = partial ?: return broken()
                val body = frame.size - 1
                // Never more than was announced, and never an empty frame.
                if (body == 0 || part.size() + body > expected) return broken()
                part.write(frame, 1, body)
                if (part.size() < expected) return Arrived.Nothing
                val whole = part.toByteArray()
                partial = null
                return when (val got = rules.onReceived(grants, deviceId, TEXT_MIME, whole, now)) {
                    is Outgoing.Text -> Arrived.Text(got.text)
                    is Outgoing.Refusal -> Arrived.Refused(got.why)
                }
            }
            else -> return broken()
        }
    }

    /** The channel or the session is gone: drop a half item and forget what was seen. The mode stays. */
    fun endSession() {
        partial = null
        rules.endSession()
    }

    private fun broken(): Arrived {
        partial = null
        return Arrived.CloseChannel
    }

    override fun toString(): String = "ClipboardLink(mode: $mode, arriving: ${partial != null})"

    companion object {
        /** One item as frames: the start, then the text in pieces. */
        internal fun framesFor(text: String): List<ByteArray> {
            val bytes = text.toByteArray(StandardCharsets.UTF_8)
            val frames = ArrayList<ByteArray>()
            frames.add(byteArrayOf(START) + """{"t":"text","v":1,"bytes":${bytes.size}}""".toByteArray())
            var at = 0
            while (at < bytes.size) {
                val end = minOf(at + CLIPBOARD_MAX_DATA_BYTES, bytes.size)
                frames.add(byteArrayOf(DATA) + bytes.copyOfRange(at, end))
                at = end
            }
            return frames
        }

        private fun framesOf(out: Outgoing): SendFrames = when (out) {
            is Outgoing.Text -> SendFrames.Frames(framesFor(out.text))
            is Outgoing.Refusal -> SendFrames.Refusal(out.why)
        }

        /**
         * The `bytes` of a start frame, read as serde reads
         * `#[serde(tag = "t", deny_unknown_fields)] enum Start { Text { v: u8, bytes: usize } }`;
         * `null` if it cannot be read or is not version 1.
         */
        private fun readStart(frame: ByteArray): ULong? = try {
            val obj = StrictJson.parse(frame, 1) as? JsonValue.Obj ?: throw JsonException()
            if (obj.entries.any { it.first != "t" && it.first != "v" && it.first != "bytes" }) throw JsonException()
            val tag = obj.all("t").singleOrNull() as? JsonValue.Str ?: throw JsonException()
            if (tag.value != "text") throw JsonException()
            val v = StrictJson.unsigned(obj.all("v").singleOrNull() ?: throw JsonException(), 255uL)
            val bytes = StrictJson.unsigned(obj.all("bytes").singleOrNull() ?: throw JsonException(), ULong.MAX_VALUE)
            if (v != VERSION) null else bytes
        } catch (_: JsonException) {
            null
        }
    }
}
