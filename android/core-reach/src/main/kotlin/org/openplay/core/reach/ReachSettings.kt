package org.openplay.core.reach

/**
 * A STUN server as the user typed it: `openplay_common::stun_uri` in
 * `crates/core/openplay-common/src/config.rs`, the same inputs accepted and
 * refused. The result is `stun:host:port` (RFC 7064), which is what libwebrtc
 * takes; the desktop's `webrtcbin` takes `stun://` instead.
 *
 * Used for a cast through a relay only, and only when the user typed one. There
 * is no built-in server.
 */
object StunServer {
    /** Rust's text, with its field's name in front, for the user. */
    const val INVALID = "STUN server must look like stun://host:port"

    private const val DEFAULT_PORT = 3478

    /** Null for an empty field. Throws [IllegalArgumentException] with [INVALID]. */
    fun parse(typed: String): String? {
        val text = typed.trim { ReachId.isRustWhitespace(it) }
        if (text.isEmpty()) return null
        val server = listOf("stun://", "stun:").firstOrNull(text::startsWith)?.let { text.removePrefix(it) } ?: text
        val colon = server.indexOf(':')
        val host = if (colon < 0) server else server.substring(0, colon)
        val port = if (colon < 0) {
            DEFAULT_PORT
        } else {
            server.substring(colon + 1).takeIf { p -> p.isNotEmpty() && p.all { it in '0'..'9' } }?.toIntOrNull()
        }
        val hostOk = host.isNotEmpty() && host[0].isAsciiLetterOrDigit() &&
            host.all { it.isAsciiLetterOrDigit() || it == '.' || it == '-' }
        require(hostOk && port != null && port in 1..65535) { INVALID }
        return "stun:$host:$port"
    }

    private fun Char.isAsciiLetterOrDigit() = this in 'a'..'z' || this in 'A'..'Z' || this in '0'..'9'
}

/** What the user typed to receive through a relay, checked (`ReachSettings` in net/reach.rs). */
class ReachSettings private constructor(val relay: RelayAddress, val stun: String?) {
    override fun toString(): String = "ReachSettings(<hidden>)"

    companion object {
        /** [relay] is needed; [stun] may be empty. The [IllegalArgumentException]'s message is for the user. */
        fun parse(relay: String, stun: String): ReachSettings {
            require(relay.trim { ReachId.isRustWhitespace(it) }.isNotEmpty()) { ReachTarget.NO_RELAY }
            val address = try {
                RelayAddress.parse(relay)
            } catch (e: ReachException) {
                throw IllegalArgumentException(e.message, e)
            }
            return ReachSettings(address, StunServer.parse(stun))
        }
    }
}
