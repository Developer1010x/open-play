package org.openplay.app.share

/**
 * The keys to press for one typed character, as Linux evdev key codes on a US
 * keyboard (what touch control's wire carries, `input/wire.rs`). Shifted
 * characters are wrapped in Left Shift. A character a US keyboard cannot type
 * gives nothing, so nothing is sent for it. The computer's own layout decides
 * what a key finally types.
 */
object TypedKeys {
    const val KEY_BACKSPACE = 14
    const val KEY_TAB = 15
    const val KEY_ENTER = 28
    const val KEY_LEFTSHIFT = 42
    const val KEY_SPACE = 57

    /** (code, pressed) pairs, in order. Every press is released. */
    fun forChar(c: Char): List<Pair<Int, Boolean>> {
        val (code, shift) = map[c] ?: return emptyList()
        val tap = listOf(code to true, code to false)
        return if (shift) listOf(KEY_LEFTSHIFT to true) + tap + listOf(KEY_LEFTSHIFT to false) else tap
    }

    /** A press and a release of one key, for keys that are not characters (Backspace, Enter). */
    fun tap(code: Int): List<Pair<Int, Boolean>> = listOf(code to true, code to false)

    private val map: Map<Char, Pair<Int, Boolean>> = buildMap {
        val rows = listOf(
            "1234567890-=" to 2,
            "qwertyuiop[]" to 16,
            "asdfghjkl;'`" to 30,
            "zxcvbnm,./" to 44,
        )
        val shifted = listOf(
            "!@#$%^&*()_+" to 2,
            "QWERTYUIOP{}" to 16,
            "ASDFGHJKL:\"~" to 30,
            "ZXCVBNM<>?" to 44,
        )
        for ((keys, first) in rows) keys.forEachIndexed { i, ch -> put(ch, (first + i) to false) }
        for ((keys, first) in shifted) keys.forEachIndexed { i, ch -> put(ch, (first + i) to true) }
        put('\\', 43 to false)
        put('|', 43 to true)
        put(' ', KEY_SPACE to false)
        put('\n', KEY_ENTER to false)
        put('\t', KEY_TAB to false)
    }
}
