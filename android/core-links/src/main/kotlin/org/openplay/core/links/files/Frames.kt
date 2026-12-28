package org.openplay.core.links.files

import org.openplay.core.links.JsonException
import org.openplay.core.links.JsonValue
import org.openplay.core.links.StrictJson
import org.openplay.core.links.hexOf

// The messages on the `files` data channel (quick_send/frame.rs). One data
// channel message is one frame: a type byte, then the body. 0x01 is a control
// frame (UTF-8 JSON with a `t` key), 0x02 file data (1 to MAX_DATA_BYTES raw
// bytes). Anything else is an error and the caller closes the channel, with one
// exception: an unknown `fail` reason is read as FailCode.OTHER.

/** The label of the data channel a transfer runs on. */
const val FILES_CHANNEL_LABEL: String = "files"

/** Longest frame, in bytes: one data channel message. */
const val MAX_FRAME_BYTES: Int = 16 * 1024

/** Most file bytes in one data frame: a frame less its type byte. */
const val MAX_DATA_BYTES: Int = MAX_FRAME_BYTES - 1

/** Version of this frame format, sent in every `offer_part`. */
const val FRAME_VERSION: UInt = 1u

private const val TYPE_CONTROL: Byte = 0x01
private const val TYPE_DATA: Byte = 0x02

/** Why a frame could not be written or read (`FrameError`). Never holds any part of the frame. */
enum class FrameError(val message: String, val rustName: String) {
    EMPTY("the frame is empty", "Empty"),
    TOO_LONG("the frame is longer than one data channel message", "TooLong"),
    UNKNOWN_TYPE("unknown frame type", "UnknownType"),
    EMPTY_DATA("a data frame with no bytes", "EmptyData"),
    BAD_CONTROL("the control frame is not valid", "BadControl"),
    VERSION("the frame format version is not supported", "Version"),
}

/** Thrown when a frame cannot be read or written; [error] says why. */
class FrameException(val error: FrameError) : Exception(error.message)

/** Why the receiver ended a transfer (`FailCode`). A fixed list: never text from the peer. */
enum class FailCode(val wire: String) {
    OFFER("offer"),
    BUSY("busy"),
    OVERRUN("overrun"),
    SHORT("short"),
    BAD_CHECKSUM("bad_checksum"),
    STALLED("stalled"),
    DISK("disk"),
    PROTOCOL("protocol"),

    /** A reason this build does not know, from a newer receiver. */
    OTHER("other"),
}

/** One file in an offer. toString never shows the path, which the sender chose. */
class FileEntry(path: List<String>, val size: ULong, sha256: ByteArray) {
    val path: List<String> = path.toList()
    private val digest = sha256.copyOf().also { require(it.size == 32) { "a SHA-256 is 32 bytes" } }
    val sha256: ByteArray get() = digest.copyOf()
    internal fun digestRef(): ByteArray = digest

    override fun equals(other: Any?): Boolean =
        other is FileEntry && other.path == path && other.size == size && other.digest.contentEquals(digest)

    override fun hashCode(): Int = path.hashCode() * 31 + size.hashCode()
    override fun toString(): String = "FileEntry { .. }"
}

/** A control message. toString is the wire name only. */
sealed class Control(val name: String) {
    /** Sender: some of the files it wants to send, numbered parts from 0. */
    class OfferPart(val v: UInt, val seq: UInt, val files: List<FileEntry>) : Control("offer_part") {
        override fun equals(other: Any?) = other is OfferPart && other.v == v && other.seq == seq && other.files == files
        override fun hashCode() = files.hashCode()
    }

    /** Sender: the list is complete. */
    data class OfferEnd(val count: UInt, val total: ULong) : Control("offer_end")

    /** Receiver: a person accepted. */
    object Accept : Control("accept")

    /** Receiver: a person declined. */
    object Decline : Control("decline")

    /** Sender: data frames for file `index` follow. */
    data class FileBegin(val index: UInt) : Control("file_begin")

    /** Sender: file `index` is complete. */
    data class FileEnd(val index: UInt) : Control("file_end")

    /** Receiver: file bytes written so far in this transfer, all files together. */
    data class Ack(val bytes: ULong) : Control("ack")

    /** Receiver: file `index` arrived whole, matched its checksum and is in place. */
    data class FileOk(val index: UInt) : Control("file_ok")

    /** Receiver: every file is in place. */
    object Done : Control("done")

    /** Either: stop this transfer now. */
    object Cancel : Control("cancel")

    /** Receiver: the transfer is over, with the reason. */
    data class Fail(val reason: FailCode) : Control("fail")

    final override fun toString(): String = name
}

/** One frame, as read from or written to the channel. toString never shows a name or a byte. */
sealed class Frame {
    /** A control frame: one [Control] message. */
    class ControlFrame(val control: Control) : Frame() {
        override fun equals(other: Any?) = other is ControlFrame && other.control == control
        override fun hashCode() = control.hashCode()
        override fun toString() = "Control($control)"
    }

    /** Bytes of the file in progress. */
    class Data(bytes: ByteArray) : Frame() {
        private val data = bytes.copyOf()
        val bytes: ByteArray get() = data.copyOf()
        val size: Int get() = data.size
        internal fun ref(): ByteArray = data
        override fun equals(other: Any?) = other is Data && other.data.contentEquals(data)
        override fun hashCode() = data.contentHashCode()
        override fun toString() = "Data(${data.size} bytes)"
    }

    /** The bytes to send as one data channel message. */
    fun encode(): ByteArray {
        val out = when (this) {
            is ControlFrame -> byteArrayOf(TYPE_CONTROL) + writeControl(control).toByteArray(Charsets.UTF_8)
            is Data -> {
                if (ref().isEmpty()) throw FrameException(FrameError.EMPTY_DATA)
                byteArrayOf(TYPE_DATA) + ref()
            }
        }
        if (out.size > MAX_FRAME_BYTES) throw FrameException(FrameError.TOO_LONG)
        return out
    }

    companion object {
        /** Reads one data channel message. */
        fun decode(message: ByteArray): Frame {
            if (message.size > MAX_FRAME_BYTES) throw FrameException(FrameError.TOO_LONG)
            if (message.isEmpty()) throw FrameException(FrameError.EMPTY)
            return when (message[0]) {
                TYPE_CONTROL -> {
                    val control = try {
                        readControl(StrictJson.parse(message, 1))
                    } catch (_: JsonException) {
                        throw FrameException(FrameError.BAD_CONTROL)
                    }
                    if (control is Control.OfferPart && control.v != FRAME_VERSION) {
                        throw FrameException(FrameError.VERSION)
                    }
                    ControlFrame(control)
                }
                TYPE_DATA -> {
                    if (message.size == 1) throw FrameException(FrameError.EMPTY_DATA)
                    Data(message.copyOfRange(1, message.size))
                }
                else -> throw FrameException(FrameError.UNKNOWN_TYPE)
            }
        }

        fun control(control: Control): ByteArray = ControlFrame(control).encode()
    }
}

// ── Writing: serde_json's output, byte for byte. Fields in declaration order, `t` first. ──

private fun writeControl(control: Control): String = buildString {
    append("{\"t\":")
    StrictJson.quote(control.name, this)
    when (control) {
        is Control.OfferPart -> {
            append(",\"v\":").append(control.v).append(",\"seq\":").append(control.seq).append(",\"files\":[")
            control.files.forEachIndexed { n, entry ->
                if (n > 0) append(',')
                append("{\"path\":[")
                entry.path.forEachIndexed { m, name ->
                    if (m > 0) append(',')
                    StrictJson.quote(name, this)
                }
                append("],\"size\":").append(entry.size).append(",\"sha256\":\"").append(hexOf(entry.digestRef())).append("\"}")
            }
            append(']')
        }
        is Control.OfferEnd -> append(",\"count\":").append(control.count).append(",\"total\":").append(control.total)
        is Control.FileBegin -> append(",\"index\":").append(control.index)
        is Control.FileEnd -> append(",\"index\":").append(control.index)
        is Control.Ack -> append(",\"bytes\":").append(control.bytes)
        is Control.FileOk -> append(",\"index\":").append(control.index)
        is Control.Fail -> append(",\"reason\":\"").append(control.reason.wire).append('"')
        Control.Accept, Control.Decline, Control.Done, Control.Cancel -> {}
    }
    append('}')
}

// ── Reading: as serde reads `#[serde(tag = "t", rename_all = "snake_case")] enum Control`. ──
// The tag is required once; a struct variant's fields are each required once;
// unknown keys are ignored (no deny_unknown_fields), repeated or not. serde's
// array form of a tagged enum or struct is refused (fixtures: `_rust_quirk`).

private const val U32: ULong = 0xFFFF_FFFFuL

private fun readControl(value: JsonValue): Control {
    val obj = value as? JsonValue.Obj ?: throw JsonException()
    val tag = obj.all("t").singleOrNull() as? JsonValue.Str ?: throw JsonException()
    fun field(key: String): JsonValue = obj.all(key).singleOrNull() ?: throw JsonException()
    fun u32(key: String): UInt = StrictJson.unsigned(field(key), U32).toUInt()
    fun u64(key: String): ULong = StrictJson.unsigned(field(key), ULong.MAX_VALUE)
    return when (tag.value) {
        "offer_part" -> {
            val v = u32("v")
            val seq = u32("seq")
            val files = (field("files") as? JsonValue.Arr ?: throw JsonException()).items.map(::readEntry)
            Control.OfferPart(v, seq, files)
        }
        "offer_end" -> {
            val count = u32("count")
            Control.OfferEnd(count, u64("total"))
        }
        "accept" -> Control.Accept
        "decline" -> Control.Decline
        "file_begin" -> Control.FileBegin(u32("index"))
        "file_end" -> Control.FileEnd(u32("index"))
        "ack" -> Control.Ack(u64("bytes"))
        "file_ok" -> Control.FileOk(u32("index"))
        "done" -> Control.Done
        "cancel" -> Control.Cancel
        "fail" -> {
            val reason = field("reason") as? JsonValue.Str ?: throw JsonException()
            Control.Fail(FailCode.entries.firstOrNull { it.wire == reason.value && it != FailCode.OTHER } ?: FailCode.OTHER)
        }
        else -> throw JsonException()
    }
}

private fun readEntry(value: JsonValue): FileEntry {
    val obj = value as? JsonValue.Obj ?: throw JsonException()
    fun field(key: String): JsonValue = obj.all(key).singleOrNull() ?: throw JsonException()
    val path = (field("path") as? JsonValue.Arr ?: throw JsonException()).items.map {
        (it as? JsonValue.Str ?: throw JsonException()).value
    }
    val size = StrictJson.unsigned(field("size"), ULong.MAX_VALUE)
    val digest = field("sha256") as? JsonValue.Str ?: throw JsonException()
    return FileEntry(path, size, hex32(digest.value))
}

/** Exactly 64 lower-case hex digits. */
private fun hex32(text: String): ByteArray {
    if (text.length != 64) throw JsonException()
    fun nibble(c: Char): Int = when (c) {
        in '0'..'9' -> c - '0'
        in 'a'..'f' -> c - 'a' + 10
        else -> throw JsonException()
    }
    return ByteArray(32) { ((nibble(text[2 * it]) shl 4) or nibble(text[2 * it + 1])).toByte() }
}
