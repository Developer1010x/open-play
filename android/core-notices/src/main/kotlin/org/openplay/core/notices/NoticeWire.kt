package org.openplay.core.notices

import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets

/**
 * The messages on the `notices` data channel, byte for byte as
 * `crates/abilities/openplay-abilities/src/notice_sync/wire.rs` writes and
 * reads them; `fixtures/notices/wire.json` pins both. The phone opens the
 * channel after the computer granted Notices and is the only side that writes.
 *
 * | kind | message |
 * |---|---|
 * | `0x01` | post: `posted_at_ms` `u64`, then five strings, each a `u16` byte length and UTF-8: id, app id, app label, title, body |
 * | `0x02` | withdraw: one string, the id |
 *
 * Only a cleaned [Notice] can be posted, so a post fits [MAX_MESSAGE_BYTES]
 * (one that would not is never written); the computer cleans it again anyway. Nothing here logs.
 */
object NoticeWire {
    const val LABEL: String = "notices"
    const val MAX_MESSAGE_BYTES: Int = 4096
    const val MAX_MESSAGES_PER_WINDOW: Int = 128
    const val WINDOW_MS: Long = 1_000

    internal const val POST = 0x01
    internal const val WITHDRAW = 0x02

    private fun putStr(out: java.io.ByteArrayOutputStream, s: String): Boolean {
        val b = s.toByteArray(StandardCharsets.UTF_8)
        if (b.size > 0xFFFF) return false
        out.write(b.size shr 8)
        out.write(b.size)
        out.write(b)
        return true
    }

    /**
     * The post message for a cleaned notice, or null if it would not fit (a
     * field over 65535 bytes or a message over [MAX_MESSAGE_BYTES]). Cleaning
     * keeps every notice far below that: null means send nothing.
     */
    fun post(n: Notice): ByteArray? = postBytes(n.postedAtMs, listOf(n.id, n.appId, n.appLabel, n.title, n.body))

    internal fun postBytes(postedAtMs: Long, fields: List<String>): ByteArray? {
        val out = java.io.ByteArrayOutputStream()
        out.write(POST)
        for (i in 7 downTo 0) out.write((postedAtMs ushr (8 * i)).toInt())
        for (s in fields) if (!putStr(out, s)) return null
        return out.toByteArray().takeIf { it.size <= MAX_MESSAGE_BYTES }
    }

    /** The withdraw message, or null for an id that would not fit. */
    fun withdraw(id: String): ByteArray? {
        val out = java.io.ByteArrayOutputStream()
        out.write(WITHDRAW)
        if (!putStr(out, id)) return null
        return out.toByteArray().takeIf { it.size <= MAX_MESSAGE_BYTES }
    }

    /** The message for one [NoticeMessage]. */
    fun encode(m: NoticeMessage): ByteArray? = when (m) {
        is NoticeMessage.Post -> post(m.notice)
        is NoticeMessage.Withdraw -> withdraw(m.id)
    }
}

/** Why a message is not this protocol (`NoticeWireError`). Close the channel. */
enum class NoticeWireError(val rustName: String) {
    EMPTY("empty"),
    TOO_LARGE("too_large"),
    UNKNOWN_KIND("unknown_kind"),
    TRUNCATED("truncated"),
    TRAILING_BYTES("trailing_bytes"),
    NOT_UTF8("not_utf8"),
    TOO_MANY("too_many"),
}

/** One message read off the channel, before any rule of [sanitize]. */
sealed interface NoticeRead {
    /** A post, with its fields as sent. */
    class Post(val raw: RawNotice) : NoticeRead {
        override fun toString(): String = "Post($raw)"
    }

    /** A withdraw of the notice with this id. Its toString shows the length only. */
    class Withdraw(val id: String) : NoticeRead {
        override fun toString(): String = "Withdraw(id_len=${id.length})"
    }

    /** Not this protocol; [error] says what was wrong. */
    data class Broken(val error: NoticeWireError) : NoticeRead
}

/** The receiving end of one `notices` channel (`NoticeReader`). */
class NoticeReader(now: Long) {
    private var windowStart = now
    private var count = 0

    private class Truncated : Exception()

    private class BadUtf8 : Exception()

    /**
     * Reads one channel message. Messages are counted in fixed windows; one over the limit, empty or too large is
     * [NoticeRead.Broken].
     */
    fun read(m: ByteArray, now: Long): NoticeRead {
        if (now > windowStart && now - windowStart >= NoticeWire.WINDOW_MS) {
            windowStart = now
            count = 0
        }
        if (count < Int.MAX_VALUE) count++
        if (count > NoticeWire.MAX_MESSAGES_PER_WINDOW) return NoticeRead.Broken(NoticeWireError.TOO_MANY)
        if (m.isEmpty()) return NoticeRead.Broken(NoticeWireError.EMPTY)
        if (m.size > NoticeWire.MAX_MESSAGE_BYTES) return NoticeRead.Broken(NoticeWireError.TOO_LARGE)
        var at = 1
        fun take(n: Int): Int {
            if (m.size - at < n) throw Truncated()
            return at.also { at += n }
        }
        fun string(): String {
            val p = take(2)
            val len = ((m[p].toInt() and 0xFF) shl 8) or (m[p + 1].toInt() and 0xFF)
            val s = take(len)
            return try {
                StandardCharsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(m, s, len))
                    .toString()
            } catch (_: CharacterCodingException) {
                throw BadUtf8()
            }
        }
        val read = try {
            when (m[0].toInt() and 0xFF) {
                NoticeWire.POST -> {
                    val t = take(8)
                    var posted = 0L
                    for (i in 0 until 8) posted = (posted shl 8) or (m[t + i].toLong() and 0xFF)
                    val id = string()
                    val appId = string()
                    val appLabel = string()
                    val title = string()
                    val body = string()
                    NoticeRead.Post(RawNotice(id, appId, appLabel, title, body, posted))
                }
                NoticeWire.WITHDRAW -> NoticeRead.Withdraw(string())
                else -> return NoticeRead.Broken(NoticeWireError.UNKNOWN_KIND)
            }
        } catch (_: Truncated) {
            return NoticeRead.Broken(NoticeWireError.TRUNCATED)
        } catch (_: BadUtf8) {
            return NoticeRead.Broken(NoticeWireError.NOT_UTF8)
        }
        if (at != m.size) return NoticeRead.Broken(NoticeWireError.TRAILING_BYTES)
        return read
    }

    override fun toString(): String = "NoticeReader { .. }"
}
