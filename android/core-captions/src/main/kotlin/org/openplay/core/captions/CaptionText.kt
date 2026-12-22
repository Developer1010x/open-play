package org.openplay.core.captions

import org.openplay.core.protocol.isHiddenOrMisleading

/**
 * Caps on what is shown; the newest lines are kept (`CaptionLimits`,
 * crates/media/openplay-captions/src/text.rs).
 */
data class CaptionLimits(val maxLineChars: Int = 42, val maxLines: Int = 2)

/**
 * Rust's `char::is_whitespace` (the Unicode White_Space property). Not
 * `Character.isWhitespace`, which leaves out U+00A0, U+2007, U+202F and U+0085.
 */
internal fun isRustWhitespace(cp: Int): Boolean =
    cp in 0x09..0x0D || cp == 0x20 || cp == 0x85 || cp == 0xA0 || cp == 0x1680 ||
        cp in 0x2000..0x200A || cp == 0x2028 || cp == 0x2029 || cp == 0x202F ||
        cp == 0x205F || cp == 0x3000

/**
 * Port of `sanitise_caption`. Model output is untrusted: hidden, control and bidi
 * characters are removed (the same rule as names on the Allow prompt), every kind
 * of white space becomes one space, lines are wrapped to [CaptionLimits.maxLineChars]
 * code points and the last [CaptionLimits.maxLines] are kept. Returns `null` if
 * nothing visible is left. Draw the result as plain text only, never as a title,
 * file name or status text. Replays fixtures/captions/text.json.
 */
fun sanitiseCaption(raw: String, limits: CaptionLimits = CaptionLimits()): List<String>? {
    val maxLine = maxOf(limits.maxLineChars, 1)
    val maxLines = maxOf(limits.maxLines, 1)
    // Bound the work: a hostile model can emit megabytes. Keep the newest part.
    val budget = sat(sat(maxLine.toLong(), maxLines.toLong()), 4)
    // Counted and cut without copying the whole input first.
    val total = raw.codePointCount(0, raw.length)
    val skip = maxOf(total.toLong() - sat(budget, 2), 0L).toInt()
    val cps = raw.substring(raw.offsetByCodePoints(0, skip)).codePoints().toArray()

    val words = mutableListOf(StringBuilder())
    for (c in cps) {
        if (isRustWhitespace(c)) {
            if (words.last().isNotEmpty()) words.add(StringBuilder())
        } else if (!isHiddenOrMisleading(c)) {
            words.last().appendCodePoint(c)
        }
    }

    val lines = mutableListOf<String>()
    var cur = StringBuilder()
    var curLen = 0
    for (word in words) {
        if (word.isEmpty()) continue
        var rest = word.codePoints().toArray()
        // A word longer than a line is split hard.
        while (rest.size > maxLine) {
            if (curLen > 0) {
                lines.add(cur.toString()); cur = StringBuilder(); curLen = 0
            }
            lines.add(String(rest, 0, maxLine))
            rest = rest.copyOfRange(maxLine, rest.size)
        }
        val n = rest.size
        if (curLen > 0 && curLen + 1 + n > maxLine) {
            lines.add(cur.toString()); cur = StringBuilder(); curLen = 0
        }
        if (curLen > 0) {
            cur.append(' '); curLen += 1
        }
        cur.append(String(rest, 0, n))
        curLen += n
    }
    if (curLen > 0) lines.add(cur.toString())
    if (lines.isEmpty()) return null
    return lines.subList(maxOf(lines.size - maxLines, 0), lines.size).toList()
}

/** Saturating multiply for non-negative values, like Rust's `saturating_mul` on usize. */
private fun sat(a: Long, b: Long): Long = if (a != 0L && b > Long.MAX_VALUE / a) Long.MAX_VALUE else a * b
