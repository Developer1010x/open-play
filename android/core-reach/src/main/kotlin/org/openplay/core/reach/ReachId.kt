package org.openplay.core.reach

import java.security.SecureRandom

/**
 * Names one parked receiver at a relay, for one sender, for a few minutes: 10
 * random characters of Crockford's base 32 and a check character, shown as
 * `XXXX-XXXX-XXX`. A port of `ReachId` in `crates/net/openplay-reach/src/id.rs`;
 * `fixtures/reach/ids.json` pins both.
 *
 * It has 50 random bits. That is enough against guessing through a relay which
 * counts failures, but it is not a password: it only allows to ask. Who gets on
 * the screen is still decided by Allow and the code.
 *
 * [toString] shows just the first two characters, so that an ID cannot get into
 * a log by accident. Use [toText] to show or send it.
 */
class ReachId private constructor(private val values: ByteArray) {
    /** The form to show and to send: `XXXX-XXXX-XXX`. */
    fun toText(): String {
        val text = StringBuilder(RANDOM_CHARS + 3)
        val all = values + check(values)
        for ((i, value) in all.withIndex()) {
            if (i > 0 && i % GROUP == 0) text.append('-')
            text.append(ALPHABET[value.toInt()])
        }
        return text.toString()
    }

    override fun equals(other: Any?): Boolean = other is ReachId && values.contentEquals(other.values)

    override fun hashCode(): Int = values.contentHashCode()

    override fun toString(): String = "ReachId(${toText().take(2)}…)"

    companion object {
        /** Crockford's base 32: no I, L, O and U. The first three are still read when typed. */
        const val ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

        /** Rust's `InvalidReachId` text, for the user. */
        const val INVALID = "This is not a valid Reach ID. Check it for a typing mistake"

        private const val RANDOM_CHARS = 10
        private const val GROUP = 4

        /** A new random ID. Only a relay makes IDs; this is for tests and a relay port. */
        fun random(random: SecureRandom = SecureRandom()): ReachId =
            ReachId(ByteArray(RANDOM_CHARS) { random.nextInt(32).toByte() })

        /** From the 10 values (each 0..31), as the fixtures give them. */
        internal fun ofValues(values: IntArray): ReachId {
            require(values.size == RANDOM_CHARS && values.all { it in 0..31 }) { "ten values in 0..31" }
            return ReachId(ByteArray(RANDOM_CHARS) { values[it].toByte() })
        }

        /**
         * Reads typed text: ignores case (ASCII only), white space (Rust's
         * `char::is_whitespace`) and dashes, and reads O as 0 and I or L as 1.
         * Null for anything else, a wrong check character included.
         */
        fun parse(text: String): ReachId? {
            val typed = text.filter { !isRustWhitespace(it) && it != '-' }
            if (typed.length != RANDOM_CHARS + 1) return null
            val values = ByteArray(RANDOM_CHARS)
            for (i in 0 until RANDOM_CHARS) values[i] = valueOf(typed[i]) ?: return null
            if (valueOf(typed[RANDOM_CHARS]) != check(values)) return null
            return ReachId(values)
        }

        /** [parse], or [IllegalArgumentException] with [INVALID]. */
        fun of(text: String): ReachId = parse(text) ?: throw IllegalArgumentException(INVALID)

        private fun valueOf(c: Char): Byte? {
            val upper = if (c in 'a'..'z') c - ('a' - 'A') else c
            val read = when (upper) {
                'O' -> '0'
                'I', 'L' -> '1'
                else -> upper
            }
            val at = ALPHABET.indexOf(read)
            return if (at < 0) null else at.toByte()
        }

        /**
         * The check character: a polynomial over GF(32), so each position has a
         * different weight. It catches every single wrong character and every swap of two.
         */
        private fun check(values: ByteArray): Byte =
            values.fold(0) { sum, value -> timesTwo(sum xor value.toInt()) }.toByte()

        /** Multiplies by x, modulo x^5 + x^2 + 1. */
        private fun timesTwo(value: Int): Int {
            val shifted = value shl 1
            return if (shifted and 0b10_0000 != 0) shifted xor 0b10_0101 else shifted
        }

        /**
         * Unicode White_Space, which Rust's `char::is_whitespace` tests. Kotlin's
         * `isWhitespace` differs (it misses U+0085, and follows the JDK's tables).
         */
        internal fun isRustWhitespace(c: Char): Boolean = when (c) {
            in '\u0009'..'\u000D', ' ', '\u0085', '\u00A0', '\u1680', in '\u2000'..'\u200A',
            '\u2028', '\u2029', '\u202F', '\u205F', '\u3000' -> true
            else -> false
        }
    }
}
