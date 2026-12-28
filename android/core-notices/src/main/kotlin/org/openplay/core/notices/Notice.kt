package org.openplay.core.notices

import org.openplay.core.protocol.isHiddenOrMisleading

/**
 * The limits of `notice_sync` (notice.rs, apps.rs, sync.rs). Lengths in
 * characters are Unicode code points, not UTF-16 units; byte limits are UTF-8.
 */
object NoticeLimits {
    const val MAX_ID_CHARS = 64
    const val MAX_APP_ID_CHARS = 128
    const val MAX_APP_LABEL_CHARS = 64
    const val MAX_TITLE_CHARS = 100
    const val MAX_BODY_CHARS = 500
    const val MAX_RAW_FIELD_BYTES = 16 * 1024
    const val MAX_ALLOWED_APPS = 200
    const val MAX_QUEUE = 20
    const val MAX_SHOWN_TRACKED = 64
    const val RATE_WINDOW_MS = 10_000L
    const val GLOBAL_RATE_MAX = 10
    const val PER_APP_RATE_MAX = 5
}

/** The field a [NoticeError] is about, named as Rust names it. */
enum class NoticeField(val rustName: String) {
    ID("id"),
    APP_ID("app id"),
    APP_LABEL("app label"),
    TITLE("title"),
    BODY("body"),
}

/** Why a notice was refused (`NoticeError`, notice.rs). Never holds text. */
data class NoticeError(val kind: Kind, val field: NoticeField?) {
    /** What was wrong with the field. */
    enum class Kind { EMPTY, TOO_LONG, BAD_CHAR, NO_TEXT }

    /** Rust's error text. */
    val message: String
        get() = when (kind) {
            Kind.EMPTY -> "${this.field!!.rustName} is empty"
            Kind.TOO_LONG -> "${this.field!!.rustName} is too long"
            Kind.BAD_CHAR -> "${this.field!!.rustName} has a character that is not allowed"
            Kind.NO_TEXT -> "the notice has no title and no body"
        }
}

/** Thrown by [sanitize]. The message names the rule and the field, never the text. */
class NoticeException(val error: NoticeError) : IllegalArgumentException(error.message)

/**
 * A notice as the phone has it, nothing about it checked (`RawNotice`).
 * `toString` shows lengths only, so a notice cannot end up in a log.
 */
data class RawNotice(
    val id: String,
    val appId: String,
    val appLabel: String,
    val title: String,
    val body: String,
    /** Milliseconds since the Unix epoch. Shown, never used for a decision. */
    val postedAtMs: Long,
) {
    override fun toString(): String = "RawNotice(title_len=${title.length}, body_len=${body.length}, ..)"
}

/**
 * A notice that passed [sanitize]: no control, bidi or hidden characters, within
 * every limit. Sanitising it again changes nothing, so this is what the phone
 * sends; the computer cleans it again anyway.
 */
class Notice internal constructor(
    val id: String,
    val appId: String,
    val appLabel: String,
    val title: String,
    val body: String,
    val postedAtMs: Long,
) {
    override fun equals(other: Any?): Boolean =
        other is Notice && id == other.id && appId == other.appId && appLabel == other.appLabel &&
            title == other.title && body == other.body && postedAtMs == other.postedAtMs

    override fun hashCode(): Int = listOf(id, appId, appLabel, title, body, postedAtMs).hashCode()

    override fun toString(): String = "Notice(title_len=${title.length}, body_len=${body.length}, ..)"
}

/**
 * Check an untrusted notice, as `sanitize` in notice.rs does. Id, app id and app
 * label that break the rules are refused; title and body are cleaned and cut.
 * At least one of title and body must have visible text left.
 *
 * @throws NoticeException
 */
fun sanitize(raw: RawNotice): Notice {
    checkPlain(NoticeField.ID, raw.id, NoticeLimits.MAX_ID_CHARS)
    checkAppId(raw.appId)
    if (utf8Len(raw.appLabel) > NoticeLimits.MAX_RAW_FIELD_BYTES) refuse(NoticeError.Kind.TOO_LONG, NoticeField.APP_LABEL)
    val appLabel = clean(raw.appLabel, keepNewlines = false, max = Int.MAX_VALUE)
    if (appLabel.isEmpty()) refuse(NoticeError.Kind.EMPTY, NoticeField.APP_LABEL)
    if (cpCount(appLabel) > NoticeLimits.MAX_APP_LABEL_CHARS) refuse(NoticeError.Kind.TOO_LONG, NoticeField.APP_LABEL)
    if (utf8Len(raw.title) > NoticeLimits.MAX_RAW_FIELD_BYTES) refuse(NoticeError.Kind.TOO_LONG, NoticeField.TITLE)
    if (utf8Len(raw.body) > NoticeLimits.MAX_RAW_FIELD_BYTES) refuse(NoticeError.Kind.TOO_LONG, NoticeField.BODY)
    val title = clean(raw.title, keepNewlines = false, max = NoticeLimits.MAX_TITLE_CHARS)
    val body = clean(raw.body, keepNewlines = true, max = NoticeLimits.MAX_BODY_CHARS)
    if (title.isEmpty() && body.isEmpty()) throw NoticeException(NoticeError(NoticeError.Kind.NO_TEXT, null))
    return Notice(raw.id, raw.appId, appLabel, title, body, raw.postedAtMs)
}

/** An app id: not blank, within the limit, no whitespace or hidden character. */
internal fun checkAppId(v: String) = checkPlain(NoticeField.APP_ID, v, NoticeLimits.MAX_APP_ID_CHARS)

private fun refuse(kind: NoticeError.Kind, field: NoticeField): Nothing =
    throw NoticeException(NoticeError(kind, field))

/**
 * `check_plain`: empty after trimming, then too long (bytes or characters),
 * then a bad character. A lone surrogate, which a Rust string cannot hold,
 * counts as a bad character.
 */
private fun checkPlain(field: NoticeField, v: String, max: Int) {
    if (v.codePoints().allMatch { isRustWhitespace(it) }) refuse(NoticeError.Kind.EMPTY, field)
    if (utf8Len(v) > NoticeLimits.MAX_RAW_FIELD_BYTES || cpCount(v) > max) refuse(NoticeError.Kind.TOO_LONG, field)
    if (v.codePoints().anyMatch { isHiddenOrMisleading(it) || isRustWhitespace(it) || isSurrogate(it) }) {
        refuse(NoticeError.Kind.BAD_CHAR, field)
    }
}

/**
 * `clean` in notice.rs: drop every hidden character, turn other whitespace into
 * one space, keep newlines only in the body (runs of blank lines become one),
 * trim, then cut to `max` characters ending with "…". Lone surrogates are
 * dropped (Rust never sees one: the phone's text must become valid UTF-8).
 */
private fun clean(v: String, keepNewlines: Boolean, max: Int): String {
    val out = StringBuilder()
    var pendingSpace = false
    var newlines = 0
    val it = v.codePoints().iterator()
    while (it.hasNext()) {
        val c = it.nextInt()
        if (c == '\n'.code && keepNewlines) {
            newlines++
            continue
        }
        if (c == '\r'.code || (isRustWhitespace(c) && !isHiddenOrMisleading(c)) || c == '\t'.code || c == '\n'.code) {
            pendingSpace = true
            continue
        }
        if (isHiddenOrMisleading(c) || isSurrogate(c)) continue
        if (out.isNotEmpty()) {
            if (newlines > 0) out.append('\n') else if (pendingSpace) out.append(' ')
        }
        newlines = 0
        pendingSpace = false
        out.appendCodePoint(c)
    }
    val s = out.toString()
    if (cpCount(s) <= max) return s
    return s.substring(0, s.offsetByCodePoints(0, max - 1)) + "…"
}

/** Rust's `char::is_whitespace`, the Unicode White_Space property. */
private fun isRustWhitespace(cp: Int): Boolean =
    cp in 0x09..0x0D || cp == 0x20 || cp == 0x85 || cp == 0xA0 || cp == 0x1680 ||
        cp in 0x2000..0x200A || cp == 0x2028 || cp == 0x2029 || cp == 0x202F ||
        cp == 0x205F || cp == 0x3000

private fun isSurrogate(cp: Int): Boolean = cp in 0xD800..0xDFFF

private fun cpCount(s: String): Int = s.codePointCount(0, s.length)

/** UTF-8 length, as Rust's `str::len`. A lone surrogate counts 3, as Java encodes it. */
private fun utf8Len(s: String): Int {
    var n = 0
    val it = s.codePoints().iterator()
    while (it.hasNext()) {
        val c = it.nextInt()
        n += when {
            c < 0x80 -> 1
            c < 0x800 -> 2
            c < 0x10000 -> 3
            else -> 4
        }
    }
    return n
}
