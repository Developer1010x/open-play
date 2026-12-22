package org.openplay.core.reach

import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets

/**
 * A JSON value as read by [StrictJson]. Objects keep every key in order,
 * repeats included, so the readers above can refuse a repeated field exactly
 * where serde does. Numbers keep their literal text.
 */
internal sealed class JsonValue {
    class Str(val value: String) : JsonValue()
    class Num(val literal: String) : JsonValue()
    class Bool(val value: Boolean) : JsonValue()
    object Null : JsonValue()
    class Arr(val items: List<JsonValue>) : JsonValue()
    class Obj(val entries: List<Pair<String, JsonValue>>) : JsonValue() {
        /** Every value under [key], in order. */
        fun all(key: String): List<JsonValue> = entries.filter { it.first == key }.map { it.second }
    }
}

/** Why a body could not be read. Never holds any part of the body. */
internal class JsonException : Exception("not valid JSON for this message")

/**
 * The JSON grammar serde_json accepts, and nothing more: UTF-8 only, no byte
 * order mark, whitespace is space, tab, line feed and carriage return, no
 * trailing commas, no leading zeros, no raw control characters in strings,
 * no lone surrogate escapes, nothing after the value, and at most 128 levels
 * of nesting (serde_json's recursion limit). A copy of core-links' StrictJson (internal there); built because the messages are
 * small and the rules matter; the files in `fixtures/links` and `fixtures/reach` pin each one.
 */
internal object StrictJson {
    private const val MAX_DEPTH = 128

    fun parse(bytes: ByteArray, offset: Int = 0): JsonValue {
        val text = try {
            StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes, offset, bytes.size - offset))
                .toString()
        } catch (_: CharacterCodingException) {
            throw JsonException()
        }
        val reader = Reader(text)
        reader.skipWhitespace()
        val value = reader.value(0)
        reader.skipWhitespace()
        if (!reader.atEnd()) throw JsonException()
        return value
    }

    /**
     * An unsigned integer in `0..max`, as serde reads one into a `u8`, `u32`
     * or `u64`: digits only, no sign (`-0` is a float to serde_json), no
     * fraction or exponent, no string.
     */
    fun unsigned(value: JsonValue, max: ULong): ULong {
        val literal = (value as? JsonValue.Num)?.literal ?: throw JsonException()
        if (literal.isEmpty() || !literal.all { it in '0'..'9' }) throw JsonException()
        val big = BigInteger(literal)
        if (big > BigInteger(max.toString())) throw JsonException()
        return big.toString().toULong()
    }

    /** serde_json's string escaping: what Rust writes, byte for byte. */
    fun quote(text: String, out: StringBuilder) {
        out.append('"')
        for (c in text) {
            when (c) {
                '"' -> out.append("\\\"")
                '\\' -> out.append("\\\\")
                '\n' -> out.append("\\n")
                '\r' -> out.append("\\r")
                '\t' -> out.append("\\t")
                '\b' -> out.append("\\b")
                '\u000C' -> out.append("\\f")
                else -> if (c < ' ') {
                    out.append("\\u00").append(HEX[c.code shr 4]).append(HEX[c.code and 0xF])
                } else {
                    out.append(c)
                }
            }
        }
        out.append('"')
    }

    private const val HEX = "0123456789abcdef"

    private class Reader(private val s: String) {
        private var i = 0

        fun atEnd() = i == s.length

        fun skipWhitespace() {
            while (i < s.length && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r')) i++
        }

        private fun next(): Char = if (i < s.length) s[i++] else throw JsonException()

        private fun expect(word: String) {
            if (!s.startsWith(word, i)) throw JsonException()
            i += word.length
        }

        fun value(depth: Int): JsonValue {
            if (i >= s.length) throw JsonException()
            return when (s[i]) {
                '{' -> obj(depth + 1)
                '[' -> arr(depth + 1)
                '"' -> JsonValue.Str(string())
                't' -> { expect("true"); JsonValue.Bool(true) }
                'f' -> { expect("false"); JsonValue.Bool(false) }
                'n' -> { expect("null"); JsonValue.Null }
                else -> number()
            }
        }

        private fun obj(depth: Int): JsonValue {
            if (depth > MAX_DEPTH) throw JsonException()
            i++ // {
            val entries = ArrayList<Pair<String, JsonValue>>()
            skipWhitespace()
            if (i < s.length && s[i] == '}') { i++; return JsonValue.Obj(entries) }
            while (true) {
                skipWhitespace()
                if (i >= s.length || s[i] != '"') throw JsonException()
                val key = string()
                skipWhitespace()
                if (next() != ':') throw JsonException()
                skipWhitespace()
                entries.add(key to value(depth))
                skipWhitespace()
                when (next()) {
                    ',' -> continue
                    '}' -> return JsonValue.Obj(entries)
                    else -> throw JsonException()
                }
            }
        }

        private fun arr(depth: Int): JsonValue {
            if (depth > MAX_DEPTH) throw JsonException()
            i++ // [
            val items = ArrayList<JsonValue>()
            skipWhitespace()
            if (i < s.length && s[i] == ']') { i++; return JsonValue.Arr(items) }
            while (true) {
                skipWhitespace()
                items.add(value(depth))
                skipWhitespace()
                when (next()) {
                    ',' -> continue
                    ']' -> return JsonValue.Arr(items)
                    else -> throw JsonException()
                }
            }
        }

        private fun number(): JsonValue {
            val start = i
            if (i < s.length && s[i] == '-') i++
            if (i >= s.length) throw JsonException()
            if (s[i] == '0') {
                i++
            } else if (s[i] in '1'..'9') {
                while (i < s.length && s[i] in '0'..'9') i++
            } else {
                throw JsonException()
            }
            if (i < s.length && s[i] == '.') {
                i++
                digits()
            }
            if (i < s.length && (s[i] == 'e' || s[i] == 'E')) {
                i++
                if (i < s.length && (s[i] == '+' || s[i] == '-')) i++
                digits()
            }
            // A digit right after a leading zero ("01") is an error, as in serde_json.
            if (i < s.length && s[i] in '0'..'9') throw JsonException()
            return JsonValue.Num(s.substring(start, i))
        }

        private fun digits() {
            val start = i
            while (i < s.length && s[i] in '0'..'9') i++
            if (i == start) throw JsonException()
        }

        private fun string(): String {
            i++ // opening quote
            val out = StringBuilder()
            while (true) {
                val c = next()
                when {
                    c == '"' -> return out.toString()
                    c == '\\' -> escape(out)
                    c < ' ' -> throw JsonException()
                    else -> out.append(c)
                }
            }
        }

        private fun escape(out: StringBuilder) {
            when (next()) {
                '"' -> out.append('"')
                '\\' -> out.append('\\')
                '/' -> out.append('/')
                'b' -> out.append('\b')
                'f' -> out.append('\u000C')
                'n' -> out.append('\n')
                'r' -> out.append('\r')
                't' -> out.append('\t')
                'u' -> {
                    val unit = hex4()
                    when {
                        unit in 0xD800..0xDBFF -> {
                            if (next() != '\\' || next() != 'u') throw JsonException()
                            val low = hex4()
                            if (low !in 0xDC00..0xDFFF) throw JsonException()
                            out.append(unit.toChar()).append(low.toChar())
                        }
                        unit in 0xDC00..0xDFFF -> throw JsonException()
                        else -> out.append(unit.toChar())
                    }
                }
                else -> throw JsonException()
            }
        }

        private fun hex4(): Int {
            var v = 0
            repeat(4) {
                // ASCII only: Character.digit would also take full-width digits.
                val d = when (val c = next()) {
                    in '0'..'9' -> c - '0'
                    in 'a'..'f' -> c - 'a' + 10
                    in 'A'..'F' -> c - 'A' + 10
                    else -> throw JsonException()
                }
                v = v * 16 + d
            }
            return v
        }
    }
}
