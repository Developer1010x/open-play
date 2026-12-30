package org.openplay.core.links.clipboard

import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.since
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.util.ArrayDeque

// Shared Clipboard: the decisions (crates/abilities/openplay-abilities/src/clipboard.rs).
// Off by default; consent first; text only, never cut short or repaired; a
// secret never leaves; no echo of an automatic copy; a rate limit both ways;
// never the text in a log, a toString or an exception.

/** Largest text, in bytes, that is sent or accepted. */
const val MAX_CLIPBOARD_BYTES: Int = 64 * 1024

/** How many recent item hashes are remembered for loop prevention. */
const val ECHO_MEMORY: Int = 8

/** Items let through per [RATE_WINDOW_MS], per direction. */
const val RATE_MAX_ITEMS: Int = 5

/** Length of the rate-limit window. */
const val RATE_WINDOW_MS: Long = 10_000

/** When copied text is sent. The default is [OFF]. */
enum class ClipboardMode {
    /** Nothing is sent or accepted. */
    OFF,

    /** Every copy is sent as it happens. */
    AUTO,

    /** A copy is sent only when the person presses "send clipboard". */
    ON_DEMAND,
}

/** What the source said about the copy. On Android, `ClipDescription.EXTRA_IS_SENSITIVE` maps to [concealed]. */
data class SourceHints(
    /** `x-kde-passwordManagerHint` was `secret`. */
    val kdePasswordManagerSecret: Boolean = false,
    /** Another "concealed" marker. */
    val concealed: Boolean = false,
    /** The source asked that history and sync tools skip it. */
    val excludeFromHistory: Boolean = false,
) {
    /** Whether any marker says "do not share this". */
    val isSensitive: Boolean get() = kdePasswordManagerSecret || concealed || excludeFromHistory

    companion object {
        /** Read the hints from `(mime type, data)` pairs of one clipboard offer. */
        fun fromMimeEntries(entries: Iterable<Pair<String, ByteArray>>): SourceHints {
            var hints = SourceHints()
            for ((mime, data) in entries) {
                when (mime) {
                    "x-kde-passwordManagerHint" ->
                        if (trimAscii(data).contentEquals("secret".toByteArray())) {
                            hints = hints.copy(kdePasswordManagerSecret = true)
                        }
                    "org.nspasteboard.ConcealedType",
                    "ExcludeClipboardContentFromMonitorProcessing",
                    -> hints = hints.copy(concealed = true)
                    "org.nspasteboard.TransientType" -> hints = hints.copy(excludeFromHistory = true)
                }
            }
            return hints
        }

        /** Rust's `<[u8]>::trim_ascii`: space, tab, line feed, form feed, carriage return (not vertical tab). */
        private fun trimAscii(data: ByteArray): ByteArray {
            fun ws(b: Byte) = b == 0x20.toByte() || b == 0x09.toByte() || b == 0x0A.toByte() ||
                b == 0x0C.toByte() || b == 0x0D.toByte()
            var start = 0
            var end = data.size
            while (start < end && ws(data[start])) start++
            while (end > start && ws(data[end - 1])) end--
            return data.copyOfRange(start, end)
        }
    }
}

/** One thing on the local clipboard, as the platform layer read it. Its toString shows the length only. */
class ClipboardItem(
    /** MIME type of [bytes], e.g. `text/plain;charset=utf-8`. */
    val mime: String,
    bytes: ByteArray,
    val hints: SourceHints = SourceHints(),
) {
    private val data = bytes.copyOf()
    val bytes: ByteArray get() = data.copyOf()
    internal fun raw(): ByteArray = data

    override fun toString(): String = "ClipboardItem(mime: $mime, len: ${data.size}, hints: $hints)"

    companion object {
        /** Plain UTF-8 text with no hints. */
        fun text(text: String): ClipboardItem =
            ClipboardItem("text/plain;charset=utf-8", text.toByteArray(StandardCharsets.UTF_8))
    }
}

/** Why an item was not sent or not accepted. Never carries the text. */
enum class Refused {
    OFF,
    WAITING_FOR_REQUEST,
    NOT_ALLOWED,
    SENSITIVE,
    NOT_TEXT,
    EMPTY,
    TOO_LARGE,
    NOT_UTF8,
    CONTROL_CHARACTERS,
    ECHO,
    RATE_LIMITED,

    ;

    /** The Rust name (`Refused::NotUtf8`), as the fixtures write it. */
    val rustName: String
        get() = name.lowercase().split('_').joinToString("") { it.replaceFirstChar(Char::uppercase) }
}

/** The result of a send: the text that may leave, or why not. */
sealed class Outgoing {
    /** Text that passed every check. Its toString shows the length only. */
    class Text internal constructor(val text: String) : Outgoing() {
        override fun toString(): String = "Text(len: ${text.toByteArray(StandardCharsets.UTF_8).size})"
    }

    /** Nothing may leave; [why] is the reason. */
    data class Refusal(val why: Refused) : Outgoing()
}

/** A fixed-size window of recent timestamps. */
internal class RateLimit {
    private val times = ArrayDeque<Long>()

    fun allow(now: Long): Boolean {
        while (true) {
            val first = times.peekFirst() ?: break
            if (since(now, first) >= RATE_WINDOW_MS.toULong()) times.removeFirst() else break
        }
        if (times.size >= RATE_MAX_ITEMS) return false
        times.addLast(now)
        return true
    }
}

/** The state of Shared Clipboard for one session with one device (`SharedClipboard`). */
class SharedClipboard {
    var mode: ClipboardMode = ClipboardMode.OFF

    /** Hashes only, never text; at most [ECHO_MEMORY]. */
    private val recent = ArrayDeque<Long>()
    private var outRate = RateLimit()
    private var inRate = RateLimit()

    /** The local clipboard changed. In [ClipboardMode.AUTO] the text comes back if it may be sent. */
    fun onLocalCopy(grants: LinkGrants, deviceId: String, item: ClipboardItem, now: Long): Outgoing =
        when (mode) {
            ClipboardMode.OFF -> Outgoing.Refusal(Refused.OFF)
            ClipboardMode.ON_DEMAND -> Outgoing.Refusal(Refused.WAITING_FOR_REQUEST)
            ClipboardMode.AUTO -> send(grants, deviceId, item, now, pressed = false)
        }

    /** The person pressed "send clipboard". A secret is still refused; the rate limit still applies. */
    fun sendNow(grants: LinkGrants, deviceId: String, item: ClipboardItem, now: Long): Outgoing {
        if (mode == ClipboardMode.OFF) return Outgoing.Refusal(Refused.OFF)
        return send(grants, deviceId, item, now, pressed = true)
    }

    /** Text arrived from the peer. On success the caller writes it to the clipboard. */
    fun onReceived(grants: LinkGrants, deviceId: String, mime: String, bytes: ByteArray, now: Long): Outgoing {
        if (mode == ClipboardMode.OFF) return Outgoing.Refusal(Refused.OFF)
        if (!grants.isGranted(deviceId, LinkAbility.CLIPBOARD)) return Outgoing.Refusal(Refused.NOT_ALLOWED)
        val text = when (val checked = checkText(mime, bytes)) {
            is Checked.Ok -> checked.text
            is Checked.No -> return Outgoing.Refusal(checked.why)
        }
        if (!inRate.allow(now)) return Outgoing.Refusal(Refused.RATE_LIMITED)
        remember(hashOf(bytes))
        return Outgoing.Text(text)
    }

    /** The session ended: forget what was seen. The mode stays. */
    fun endSession() {
        recent.clear()
        outRate = RateLimit()
        inRate = RateLimit()
    }

    private fun send(grants: LinkGrants, deviceId: String, item: ClipboardItem, now: Long, pressed: Boolean): Outgoing {
        if (!grants.isGranted(deviceId, LinkAbility.CLIPBOARD)) return Outgoing.Refusal(Refused.NOT_ALLOWED)
        if (item.hints.isSensitive) return Outgoing.Refusal(Refused.SENSITIVE)
        val text = when (val checked = checkText(item.mime, item.raw())) {
            is Checked.Ok -> checked.text
            is Checked.No -> return Outgoing.Refusal(checked.why)
        }
        val hash = hashOf(item.raw())
        if (!pressed && recent.contains(hash)) return Outgoing.Refusal(Refused.ECHO)
        if (!outRate.allow(now)) return Outgoing.Refusal(Refused.RATE_LIMITED)
        remember(hash)
        return Outgoing.Text(text)
    }

    private fun remember(hash: Long) {
        if (recent.size >= ECHO_MEMORY) recent.removeFirst()
        recent.addLast(hash)
    }

    override fun toString(): String = "SharedClipboard(mode: $mode)"
}

private sealed class Checked {
    class Ok(val text: String) : Checked()
    class No(val why: Refused) : Checked()
}

private fun checkText(mime: String, bytes: ByteArray): Checked {
    if (!isTextMime(mime)) return Checked.No(Refused.NOT_TEXT)
    if (bytes.size > MAX_CLIPBOARD_BYTES) return Checked.No(Refused.TOO_LARGE)
    val text = try {
        StandardCharsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes))
            .toString()
    } catch (_: CharacterCodingException) {
        return Checked.No(Refused.NOT_UTF8)
    }
    if (text.isEmpty()) return Checked.No(Refused.EMPTY)
    // C0, DEL and C1 (Rust's `char::is_control`): an escape sequence pasted
    // into a terminal can act. Tab, line feed and carriage return are text.
    if (text.any { (it.code <= 0x1F || it.code in 0x7F..0x9F) && it != '\t' && it != '\n' && it != '\r' }) {
        return Checked.No(Refused.CONTROL_CHARACTERS)
    }
    return Checked.Ok(text)
}

/** Rust's `str::trim`: the Unicode White_Space property, written out. */
internal fun isRustWhitespace(c: Char): Boolean {
    val cp = c.code
    return cp in 0x09..0x0D || cp == 0x20 || cp == 0x85 || cp == 0xA0 || cp == 0x1680 ||
        cp in 0x2000..0x200A || cp == 0x2028 || cp == 0x2029 || cp == 0x202F ||
        cp == 0x205F || cp == 0x3000
}

private fun rustTrim(s: String): String = s.trim(::isRustWhitespace)

private fun asciiLower(s: String): String =
    buildString(s.length) { for (c in s) append(if (c in 'A'..'Z') c + 32 else c) }

private fun isTextMime(mime: String): Boolean {
    val lower = asciiLower(rustTrim(mime))
    if (lower == "utf8_string") return true
    val parts = lower.split(';').map(::rustTrim)
    if (parts.first() != "text/plain") return false
    // Only UTF-8 is understood; another charset is refused, not converted.
    return parts.drop(1).all { p ->
        if (p.startsWith("charset=")) p.removePrefix("charset=").trim('"').let { it == "utf-8" || it == "utf8" } else true
    }
}

/** 64 bits of SHA-256. Only compared with itself, never sent (Rust uses its own hasher). */
private fun hashOf(bytes: ByteArray): Long {
    val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
    return ByteBuffer.wrap(digest).long
}
