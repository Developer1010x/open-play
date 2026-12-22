package org.openplay.core.captions

import java.util.Locale

/**
 * Which words of a result are new (port of `Committer`,
 * crates/media/openplay-captions/src/commit.rs). Words are compared after
 * lower-casing and dropping everything that is not a letter or digit. If the
 * start of the new text equals the end of what was shown, for at least
 * [MIN_OVERLAP] words, that run is dropped; if the whole new text equals the end
 * of what was shown, all of it is dropped. Replays fixtures/captions/commit.json.
 *
 * Words are held in memory only; [toString] prints a count.
 */
class Committer {
    private val tail = ArrayDeque<String>()

    /** The part of [text] not shown yet (words joined by one space), remembered as shown. */
    fun commit(text: String): String {
        val words = splitWhitespace(text)
        val norm = words.map(::normal)
        val most = minOf(tail.size, words.size)
        var skip = 0
        for (k in most downTo 1) {
            if (k < MIN_OVERLAP && k != words.size) continue
            val start = tail.size - k
            if ((0 until k).all { tail[start + it] == norm[it] }) {
                skip = k
                break
            }
        }
        for (w in norm.subList(skip, norm.size)) {
            tail.addLast(w)
            if (tail.size > TAIL_WORDS) tail.removeFirst()
        }
        return words.subList(skip, words.size).joinToString(" ")
    }

    /** Forget what was shown (after a pause the same words may be said again). */
    fun reset() = tail.clear()

    override fun toString() = "Committer(<${tail.size} words>)"

    companion object {
        const val TAIL_WORDS = 40
        const val MIN_OVERLAP = 2
    }
}

/** Rust's `str::split_whitespace`. */
internal fun splitWhitespace(text: String): List<String> {
    val out = mutableListOf<String>()
    var cur = StringBuilder()
    text.codePoints().forEach { cp ->
        if (isRustWhitespace(cp)) {
            if (cur.isNotEmpty()) { out.add(cur.toString()); cur = StringBuilder() }
        } else {
            cur.appendCodePoint(cp)
        }
    }
    if (cur.isNotEmpty()) out.add(cur.toString())
    return out
}

/** Rust's `char::is_alphanumeric`: the Alphabetic property, or a number (Nd, Nl, No). */
private fun isRustAlphanumeric(cp: Int): Boolean {
    if (Character.isAlphabetic(cp)) return true
    return when (Character.getType(cp).toByte()) {
        Character.DECIMAL_DIGIT_NUMBER, Character.LETTER_NUMBER, Character.OTHER_NUMBER -> true
        else -> false
    }
}

/** Letters and digits only, each lower-cased on its own (as Rust's `char::to_lowercase`). */
private fun normal(word: String): String {
    val out = StringBuilder()
    word.codePoints().forEach { cp ->
        if (isRustAlphanumeric(cp)) out.append(String(Character.toChars(cp)).lowercase(Locale.ROOT))
    }
    return out.toString()
}
