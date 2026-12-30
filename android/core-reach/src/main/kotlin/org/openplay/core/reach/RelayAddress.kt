package org.openplay.core.reach

/**
 * The address of a relay, as the user typed it: `relay.example.org`, with `wss://`
 * in front or a port behind if wanted. A port of `RelayAddress` in
 * `crates/net/openplay-reach/src/client.rs`, pinned by `fixtures/reach/addresses.json`.
 *
 * Always `wss://`. Plain `ws://` is accepted only for a loopback IP address, which
 * is for tests. Rust parses with the `url` crate; this reads a strict subset of
 * that and refuses the rest, so it may refuse more than Rust (the cases are named
 * in `ReachFixturesTest`), never less: no international names, no IPv4 in
 * short or hex forms.
 */
class RelayAddress private constructor(
    val secure: Boolean,
    /** A lower-case name, a dotted IPv4 address, or an IPv6 address without brackets. */
    val host: String,
    val port: Int,
    private val ipv6: Boolean,
) {
    /** `host` as it goes into a URL or a `Host` header. */
    val hostForUrl: String get() = if (ipv6) "[$host]" else host

    /** `wss://name[:port]`, to show or compare. [toString] hides it, so that it cannot get into a log. */
    fun toText(): String {
        val scheme = if (secure) "wss" else "ws"
        val default = if (secure) 443 else 80
        return if (port == default) "$scheme://$hostForUrl" else "$scheme://$hostForUrl:$port"
    }

    override fun equals(other: Any?): Boolean = other is RelayAddress && toText() == other.toText()

    override fun hashCode(): Int = toText().hashCode()

    override fun toString(): String = "RelayAddress(<hidden>)"

    companion object {
        const val CANNOT_BE_READ = "it cannot be read"
        const val NAME_MISSING = "the name is missing"
        const val MUST_BE_WSS = "it must start with wss://"
        const val ONLY_NAME_AND_PORT = "only a name and a port are allowed"

        /** Reads what the user typed, or throws [ReachException] with [ReachError.BAD_ADDRESS]. */
        fun parse(typed: String): RelayAddress {
            val text = typed.trim { ReachId.isRustWhitespace(it) }
            val full = if (text.contains("://")) text else "wss://$text"
            val schemeEnd = full.indexOf("://")
            val scheme = full.substring(0, schemeEnd).lowercase()
            if (scheme.isEmpty() || scheme[0] !in 'a'..'z' ||
                !scheme.all { it in 'a'..'z' || it in '0'..'9' || it in "+-." }
            ) {
                throw bad(CANNOT_BE_READ)
            }
            val rest = full.substring(schemeEnd + 3)
            val authorityEnd = rest.indexOfFirst { it == '/' || it == '?' || it == '#' || it == '\\' }
                .let { if (it < 0) rest.length else it }
            var authority = rest.substring(0, authorityEnd)
            val tail = rest.substring(authorityEnd)

            val hasUser = authority.contains('@')
            if (hasUser) authority = authority.substringAfterLast('@')
            if (authority.isEmpty()) throw bad(CANNOT_BE_READ)

            val ipv6 = authority.startsWith('[')
            val hostText: String
            val portText: String?
            if (ipv6) {
                val close = authority.indexOf(']')
                if (close < 0) throw bad(CANNOT_BE_READ)
                hostText = authority.substring(1, close)
                val after = authority.substring(close + 1)
                portText = when {
                    after.isEmpty() -> null
                    after.startsWith(':') -> after.substring(1)
                    else -> throw bad(CANNOT_BE_READ)
                }
            } else {
                val colon = authority.indexOf(':')
                hostText = if (colon < 0) authority else authority.substring(0, colon)
                portText = if (colon < 0) null else authority.substring(colon + 1)
            }

            val secure = when (scheme) {
                "wss" -> true
                "ws" -> false
                else -> null
            }
            val port = when {
                portText.isNullOrEmpty() -> if (secure == false) 80 else 443
                portText.all { it in '0'..'9' } && portText.length <= 5 && portText.toInt() <= 65535 -> portText.toInt()
                else -> throw bad(CANNOT_BE_READ)
            }
            val host: String
            val loopback: Boolean
            if (ipv6) {
                val groups = Ipv6.parse(hostText) ?: throw bad(CANNOT_BE_READ)
                host = Ipv6.format(groups)
                loopback = groups.dropLast(1).all { it == 0 } && groups.last() == 1
            } else {
                val ipv4 = Ipv4.parse(hostText)
                if (ipv4 != null) {
                    host = ipv4.joinToString(".")
                    loopback = ipv4[0] == 127
                } else {
                    host = domain(hostText)
                    loopback = false
                }
            }

            if (secure == null || (!secure && !loopback)) throw bad(MUST_BE_WSS)
            val path = tail.substringBefore('?').substringBefore('#')
            val extras = hasUser || tail.contains('?') || tail.contains('#') || (path != "" && path != "/")
            if (extras) throw bad(ONLY_NAME_AND_PORT)
            return RelayAddress(secure, host, port, ipv6)
        }

        /** An ASCII name, lower-cased. Anything `url` would turn into IDNA or an IPv4 address is refused. */
        private fun domain(text: String): String {
            if (text.isEmpty()) throw bad(CANNOT_BE_READ)
            val name = text.lowercase()
            val allowed = name.all { it in 'a'..'z' || it in '0'..'9' || it == '-' || it == '.' || it == '_' }
            // `url` reads a name ending in a number (`127.1`, `0x7f.1`) as an IPv4 address.
            val last = name.trimEnd('.').substringAfterLast('.')
            val numeric = last.isNotEmpty() && (last.all { it in '0'..'9' } || last.startsWith("0x"))
            if (!allowed || numeric || name.split('.').any { it.startsWith("xn--") }) throw bad(CANNOT_BE_READ)
            return name
        }

        private fun bad(why: String) = ReachException(ReachError.BAD_ADDRESS, why)
    }

    private object Ipv4 {
        /** Four decimal numbers 0..255 with no leading zeros, or null. */
        fun parse(text: String): IntArray? {
            val parts = text.split('.')
            if (parts.size != 4) return null
            val out = IntArray(4)
            for ((i, part) in parts.withIndex()) {
                if (part.isEmpty() || part.length > 3 || !part.all { it in '0'..'9' }) return null
                if (part.length > 1 && part[0] == '0') return null
                out[i] = part.toInt()
                if (out[i] > 255) return null
            }
            return out
        }
    }

    private object Ipv6 {
        /** Eight groups, from hex groups with at most one `::`. No embedded IPv4, no zone. */
        fun parse(text: String): IntArray? {
            if (text.isEmpty() || !text.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' || it == ':' }) return null
            val halves = text.split("::")
            if (halves.size > 2) return null
            fun groups(part: String): List<Int>? =
                if (part.isEmpty()) {
                    emptyList()
                } else {
                    part.split(':').map { g -> if (g.isEmpty() || g.length > 4) return null else g.toInt(16) }
                }
            val head = groups(halves[0]) ?: return null
            val tail = if (halves.size == 2) groups(halves[1]) ?: return null else emptyList()
            val missing = 8 - head.size - tail.size
            if (halves.size == 2 && missing < 1) return null
            if (halves.size == 1 && missing != 0) return null
            return (head + List(missing) { 0 } + tail).toIntArray()
        }

        /** As `url` writes it: lower-case hex, the longest run of two or more zero groups as `::`. */
        fun format(groups: IntArray): String {
            var bestAt = -1
            var bestLen = 1
            var i = 0
            while (i < 8) {
                if (groups[i] == 0) {
                    var j = i
                    while (j < 8 && groups[j] == 0) j++
                    if (j - i > bestLen) {
                        bestAt = i
                        bestLen = j - i
                    }
                    i = j
                } else {
                    i++
                }
            }
            if (bestAt < 0) return groups.joinToString(":") { it.toString(16) }
            val left = groups.copyOfRange(0, bestAt).joinToString(":") { it.toString(16) }
            val right = groups.copyOfRange(bestAt + bestLen, 8).joinToString(":") { it.toString(16) }
            return "$left::$right"
        }
    }
}
