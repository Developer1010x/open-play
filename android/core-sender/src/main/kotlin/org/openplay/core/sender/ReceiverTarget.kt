package org.openplay.core.sender

import org.openplay.core.reach.ReachTarget
import java.security.MessageDigest

/**
 * Where a share goes. Types of their own, never one type with a flag
 * (docs/android-receiver-design.md, 9a; `ManualOpenPlay` in
 * `crates/apps/openplay-sender/src/receiver_list.rs`): nothing that arrives from
 * the network can build a [Manual] or a [Reach], so nothing from the network can
 * turn the pin off.
 */
sealed interface ReceiverTarget {
    val name: String
    val addresses: List<HostPort>

    /**
     * The ICE servers for the share's video. None, except for a [Reach] target for
     * which the user typed a STUN server: one would learn that a cast is going on.
     */
    val iceServers: List<String> get() = emptyList()

    /**
     * A receiver on another network, reached once through a relay with a typed
     * Reach ID. Unpinned: the code, asked every time, is the check, and nothing is
     * remembered. Only [ReachTarget.typed] makes the [reach] inside.
     */
    class Reach(val reach: ReachTarget) : ReceiverTarget {
        override val name: String get() = "the Reach receiver"
        override val addresses: List<HostPort> get() = emptyList()
        override val iceServers: List<String> get() = listOfNotNull(reach.stun)
    }

    /**
     * Found by browsing `_openplay._tcp`. TLS is pinned to [fingerprint], with no
     * fallback to an unpinned connection. Build it with [fromAdvert], which
     * refuses an entry without a valid fingerprint or address.
     */
    class Discovered private constructor(
        override val name: String,
        override val addresses: List<HostPort>,
        /** Upper-case hex pairs joined by `:`, as in the `fp` TXT value. */
        val fingerprint: String,
    ) : ReceiverTarget {
        companion object {
            /**
             * The browse rules of `crates/net/openplay-discovery/src/browser.rs`:
             * a port, at least one address and a valid `fp`, or nothing. The name
             * is cleaned (`clean_display_name` in record.rs), falling back to the
             * mDNS instance name.
             */
            fun fromAdvert(instance: String, displayName: String?, fp: String?, hosts: List<String>, port: Int): Discovered? {
                if (port !in 1..65535 || fp == null || !Fingerprint.isValid(fp)) return null
                val addresses = hosts.filter { it.isNotBlank() }.distinct().map { HostPort(it, port) }
                if (addresses.isEmpty()) return null
                val name = Names.cleanText(displayName.orEmpty(), Names.MAX_NAME).ifEmpty { Names.cleanText(instance, Names.MAX_NAME) }
                return Discovered(name, addresses, Fingerprint.canonical(fp))
            }
        }
    }

    /**
     * Typed in by the user as an address. TLS is unpinned; the 6-digit code,
     * bound to the certificate this connection saw, is what authenticates the
     * receiver ("Receivers added by IP" in CLAUDE.md).
     */
    class Manual(val address: HostPort) : ReceiverTarget {
        override val name: String get() = address.toString()
        override val addresses: List<HostPort> get() = listOf(address)

        companion object {
            /** `host` or `host:port` (`[v6]:port` for IPv6); the port defaults to 7290. Null if unusable. */
            fun parse(text: String, defaultPort: Int = DEFAULT_PORT): Manual? {
                val t = text.trim()
                if (t.isEmpty() || t.length > 255 || t.any { it.isWhitespace() || it == '/' || it == '@' }) return null
                val (host, port) = when {
                    t.startsWith("[") -> {
                        val end = t.indexOf(']')
                        if (end < 0) return null
                        val rest = t.substring(end + 1)
                        val port = if (rest.isEmpty()) defaultPort else rest.removePrefix(":").toIntOrNull() ?: return null
                        if (rest.isNotEmpty() && !rest.startsWith(":")) return null
                        t.substring(1, end) to port
                    }
                    t.count { it == ':' } == 1 -> {
                        val (h, p) = t.split(':')
                        h to (p.toIntOrNull() ?: return null)
                    }
                    else -> t to defaultPort
                }
                if (host.isEmpty() || port !in 1..65535) return null
                return Manual(HostPort(host, port))
            }
        }
    }

    companion object {
        /** `DEFAULT_PORT` in openplay-common. */
        const val DEFAULT_PORT = 7290
    }
}

/** A host and a port. An IPv6 host prints in brackets. */
data class HostPort(val host: String, val port: Int) {
    override fun toString(): String = if (host.contains(':')) "[$host]:$port" else "$host:$port"
}

/** SHA-256 certificate fingerprints, as `certificate_fingerprint` in `crates/core/openplay-crypto/src/lib.rs`. */
object Fingerprint {
    /** Upper-case hex pairs joined by `:`. Checked against `fixtures/crypto/certificate_fingerprint.json`. */
    fun of(der: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(der).joinToString(":") { "%02X".format(it.toInt() and 0xFF) }

    /** Lower-case hex with every non-hex character dropped (`normalise` in pairing.rs and tls.rs). */
    fun normalise(fingerprint: String): String =
        fingerprint.filter { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }.lowercase()

    /** `is_valid_fingerprint` (record.rs): exactly 64 hex digits, colons allowed, at most 95 characters. */
    fun isValid(fp: String): Boolean =
        fp.length <= 95 && fp.all { it == ':' || it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' } &&
            fp.count { it != ':' } == 64

    /** The `A3:B2:...` form of any valid fingerprint. */
    fun canonical(fp: String): String = normalise(fp).uppercase().chunked(2).joinToString(":")
}

/** Text from the network or the user, made safe to show or send. */
object Names {
    /** `MAX_NAME` in record.rs; `MAX_NAME_CHARS` in message.rs. */
    const val MAX_NAME = 64

    /** `is_hostile` (record.rs): controls, bidi overrides, zero-width and format characters, line separators. */
    fun isHostile(cp: Int): Boolean =
        cp in 0x00..0x1F || cp in 0x7F..0x9F ||
            cp in 0x200B..0x200F || cp in 0x202A..0x202E || cp == 0x2028 || cp == 0x2029 ||
            cp in 0x2060..0x2064 || cp in 0x2066..0x2069 || cp == 0xFEFF

    /** `clean_text` (record.rs): drop hostile characters, trim, keep at most [max] characters. */
    fun cleanText(raw: String, max: Int): String {
        val kept = StringBuilder()
        raw.codePoints().filter { !isHostile(it) }.forEach { kept.appendCodePoint(it) }
        val trimmed = kept.toString().trim()
        val out = StringBuilder()
        var n = 0
        val it = trimmed.codePoints().iterator()
        while (it.hasNext() && n < max) {
            out.appendCodePoint(it.nextInt())
            n++
        }
        return out.toString()
    }
}
