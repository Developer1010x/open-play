package org.openplay.core.links.files

import org.openplay.core.links.clipboard.isRustWhitespace
import org.openplay.core.protocol.isHiddenOrMisleading
import java.nio.charset.StandardCharsets

/** Longest name accepted, in UTF-8 bytes. Under the usual 255-byte limit so that " (9999)" fits after it. */
const val MAX_NAME_BYTES: Int = 200

/** Why a name was refused (`NameError`). Never holds the name. */
enum class NameError(val message: String, val rustName: String) {
    EMPTY("the file name is empty", "Empty"),
    TOO_LONG("the file name is too long", "TooLong"),
    PATH_LIKE("the file name has a folder part (a slash, backslash, `..` or a drive)", "PathLike"),
    HIDDEN_CHARACTER("the file name has a control, hidden or direction-changing character", "HiddenCharacter"),
    BAD_CHARACTER("the file name has a character Windows does not allow", "BadCharacter"),
    RESERVED("the file name is reserved on Windows", "Reserved"),
}

/** A name was refused. The message is fixed text, never the name. */
class NameException(val error: NameError) : Exception(error.message)

/** The result of [sanitizeFileName]. */
sealed class SanitizedName {
    /** The cleaned name. */
    data class Ok(val name: String) : SanitizedName()
    /** The name is refused; [error] says why. */
    data class Refused(val error: NameError) : SanitizedName()
}

/**
 * Turn a name from the network into one safe file name, or refuse it
 * (`sanitize_file_name`, quick_send/name.rs). Refused: empty, `.` and `..`,
 * any `/`, `\` or `:`, control, hidden and bidi characters, `<>"|?*`, our
 * own temporary names, Windows device names (also with an extension), and
 * more than [MAX_NAME_BYTES]. Only spaces at the start and spaces and dots at
 * the end are trimmed; a name empty after that is refused.
 */
fun sanitizeFileName(raw: String): SanitizedName {
    fun no(error: NameError) = SanitizedName.Refused(error)
    if (utf8Len(raw) > MAX_NAME_BYTES * 4) return no(NameError.TOO_LONG) // do not scan a huge string
    if (raw.any { it == '/' || it == '\\' || it == ':' }) return no(NameError.PATH_LIKE)
    // A lone surrogate cannot be in a Rust string; here it is refused as hidden.
    if (raw.codePoints().anyMatch { isHiddenOrMisleading(it) || it in 0xD800..0xDFFF }) {
        return no(NameError.HIDDEN_CHARACTER)
    }
    if (raw.any { it in "<>\"|?*" }) return no(NameError.BAD_CHARACTER)
    // Our own temporary files are `.openplay-<run>-<id>-<n>.part`.
    if (asciiLower(raw.trimStart(::isRustWhitespace)).startsWith(".openplay-")) return no(NameError.BAD_CHARACTER)
    val name = raw.trimStart(' ').trimEnd(' ', '.')
    if (name.isEmpty()) {
        // "", "   ", ".", ".." and "..." all end here.
        return no(
            if (raw.isNotEmpty() && raw.all { it == '.' || it == ' ' } && raw.contains("..")) {
                NameError.PATH_LIKE
            } else {
                NameError.EMPTY
            },
        )
    }
    if (utf8Len(name) > MAX_NAME_BYTES) return no(NameError.TOO_LONG)
    if (isReserved(name)) return no(NameError.RESERVED)
    return SanitizedName.Ok(name)
}

/** [sanitizeFileName], throwing [NameException] on a refusal. */
fun sanitizedFileName(raw: String): String = when (val r = sanitizeFileName(raw)) {
    is SanitizedName.Ok -> r.name
    is SanitizedName.Refused -> throw NameException(r.error)
}

private fun isReserved(name: String): Boolean {
    // The device name is what comes before the first dot ("con.txt" is CON).
    // Rust's `to_uppercase` is full Unicode case mapping, as is Java's with
    // Locale.ROOT ("conın$" is CONIN$ in both).
    val up = name.substringBefore('.').trimEnd(' ').uppercase()
    if (up in setOf("CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$")) return true
    // COM1-9 and LPT1-9, including the superscript digits Windows also treats as device numbers.
    for (prefix in listOf("COM", "LPT")) {
        if (up.startsWith(prefix)) {
            val rest = up.substring(prefix.length)
            if (rest.codePointCount(0, rest.length) == 1) {
                val c = rest.codePointAt(0)
                if (c in '1'.code..'9'.code || c == 0xB9 || c == 0xB2 || c == 0xB3) return true
            }
        }
    }
    return false
}

private fun utf8Len(s: String): Int = s.toByteArray(StandardCharsets.UTF_8).size

private fun asciiLower(s: String): String =
    buildString(s.length) { for (c in s) append(if (c in 'A'..'Z') c + 32 else c) }
