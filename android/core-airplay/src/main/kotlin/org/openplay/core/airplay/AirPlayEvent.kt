package org.openplay.core.airplay

/**
 * What the Rust receiver reports (`facade::Event` in
 * `crates/protocols/openplay-airplay-rx-jni`): one line, fields separated by
 * tabs, free text last. Names are the sender's choice, already cleaned of
 * control characters by Rust; the prompt must still say so.
 */
sealed interface AirPlayEvent {
    /** Show Allow and Deny. [remembered]: the stored name of a known device, or empty. */
    data class Ask(val ticket: Long, val peer: String, val remembered: String) : AirPlayEvent

    /** Show this code for the device to type. Never log it. */
    data class Code(val ticket: Long, val code: String) : AirPlayEvent

    /** Take down the prompt or code of [ticket], and no other. */
    data class Clear(val ticket: Long) : AirPlayEvent

    /** A device paired with the code and started a cast. */
    data class Remember(val keyHex: String, val name: String) : AirPlayEvent

    /** Read from a `cast_started` line; [name] is the rest of the line. */
    data class CastStarted(val name: String) : AirPlayEvent

    /** Read from a `cast_ended` line. */
    data object CastEnded : AirPlayEvent

    /** Read from a `format` line: a width and a height, neither negative. */
    data class Format(val width: Int, val height: Int) : AirPlayEvent

    /** Read from a `paused` line. */
    data object Paused : AirPlayEvent

    /** Read from a `resumed` line. */
    data object Resumed : AirPlayEvent

    /** Read from a `video_ended` line. */
    data object VideoEnded : AirPlayEvent

    /** One request and its answer, for a test log: no body, code, key, name or address. */
    data class Trace(val line: String) : AirPlayEvent

    companion object {
        /** Null for a line this version does not know: skip it, never guess. */
        fun parse(line: String): AirPlayEvent? {
            val kind = line.substringBefore('\t')
            val rest = if (line.length > kind.length) line.substring(kind.length + 1) else ""
            return when (kind) {
                "ask" -> rest.split('\t', limit = 3).takeIf { it.size == 3 }?.let { f ->
                    f[0].toLongOrNull()?.let { Ask(it, f[1], f[2]) }
                }
                "code" -> rest.split('\t', limit = 2).takeIf { it.size == 2 }?.let { f ->
                    f[0].toLongOrNull()?.let { Code(it, f[1]) }
                }
                "clear" -> rest.toLongOrNull()?.let { Clear(it) }
                "remember" -> rest.split('\t', limit = 2).takeIf { it.size == 2 && KEY.matches(it[0]) }
                    ?.let { Remember(it[0], it[1]) }
                "cast_started" -> CastStarted(rest)
                "cast_ended" -> CastEnded.takeIf { rest.isEmpty() }
                "format" -> rest.split('\t').takeIf { it.size == 2 }?.let { f ->
                    val w = f[0].toIntOrNull()
                    val h = f[1].toIntOrNull()
                    if (w != null && h != null && w >= 0 && h >= 0) Format(w, h) else null
                }
                "paused" -> Paused.takeIf { rest.isEmpty() }
                "resumed" -> Resumed.takeIf { rest.isEmpty() }
                "video_ended" -> VideoEnded.takeIf { rest.isEmpty() }
                "trace" -> Trace(rest)
                else -> null
            }
        }

        private val KEY = Regex("[0-9a-f]{64}")
    }
}
