package org.openplay.core.links.pickup

import org.openplay.core.links.clipboard.isRustWhitespace
import org.openplay.core.protocol.isHiddenOrMisleading

/*
 * Pick Up's link check, ported from `validate_link` in
 * crates/abilities/openplay-abilities/src/link.rs.
 *
 * Rust parses with the `url` crate (WHATWG URL parsing plus UTS 46 for host
 * names). The JDK has neither, and this port does not re-implement them.
 * Instead it accepts a strict subset whose normalised form it can compute
 * exactly, and refuses everything else with [LinkError.UNSUPPORTED]. The rule:
 *
 *  - **Never more permissive than Rust.** Every link accepted here is accepted
 *    by Rust, with the identical normalised URL, host, port and flags.
 *  - A refusal where Rust would accept is allowed; each one in the shared
 *    vectors is listed by name in PickUpFixturesTest (fixtures/links/pickup.json),
 *    so a new difference fails the test.
 *  - Any other refusal ([LinkError.TOO_LONG] ... [LinkError.USERINFO]) is
 *    the error Rust gives for the same input.
 *
 * The subset, after Rust's own length and hidden-character checks:
 *  - ASCII only (no international names, no non-ASCII path).
 *  - `http` or `https`, any case, followed by exactly `//` (no `https:x`,
 *    `https:///x`), and no backslash anywhere.
 *  - Host: letters, digits, `-` and `.`, no empty label (so no trailing dot),
 *    no `xn--` label (punycode is refused, so [PickUpLink.isIdn] is always
 *    false here). A host whose last label is a number is read as IPv4 the
 *    WHATWG way (`2130706433`, `0x7f.1`, `0177.0.0.1`). IPv6 in brackets,
 *    without an embedded IPv4 part or a zone.
 *  - Port: digits, at most 65535; the default port (80/443) is dropped.
 *  - No user name or password, not even an empty one (`https://@host/`).
 *  - Path: letters, digits and `-._~!$&'()*+,;=:@/%`; no `.` or `..`
 *    segment, plain or as `%2e`. Query: the same without `'`, plus `?`.
 *    Fragment: the same as the path, plus `?`. `%` must start a `%XX` escape.
 *    Nothing in the subset is changed by percent-encoding, so it is kept
 *    byte for byte.
 */

/** Longest link text accepted, in characters (code points), before and after normalising. */
const val MAX_LINK_CHARS = 2048

/** Longest link a question draws; the whole one is what Open opens. */
const val MAX_SHOWN_LINK_CHARS = 160

/**
 * A checked link as a question draws it: cut in the middle when long, so that
 * its beginning and end are both seen and the buttons stay near the host. A
 * checked link is ASCII here, so no character is split.
 */
fun linkForDisplay(url: String): String = if (url.length <= MAX_SHOWN_LINK_CHARS) {
    url
} else {
    url.take(100) + "\u2026" + url.takeLast(MAX_SHOWN_LINK_CHARS - 101)
}

/** Longest host name, without a final dot: the limit of DNS (`MAX_HOST_CHARS`). */
private const val MAX_HOST_CHARS = 253

/** Why a link was refused. Never holds the link. */
enum class LinkError(val reason: String, val rustName: String?) {
    TOO_LONG("the link is too long", "too_long"),
    HIDDEN_CHARACTER("the link has a space, control, hidden or direction-changing character", "hidden_character"),
    MALFORMED("the link is not a valid web address", "malformed"),
    SCHEME("only http and https links can be opened", "scheme"),
    NO_HOST("the link has no host", "no_host"),
    USERINFO("a link with a user name or password is refused", "userinfo"),

    /**
     * Kotlin only: the link is outside the subset this port can check exactly
     * (see the file comment). Rust may accept it. Never a reason to open it.
     */
    UNSUPPORTED("this link uses a form that cannot be opened here", null),
}

/** A checked link. [url] is the normalised form: open this, never the raw text. */
class PickUpLink internal constructor(
    /** The normalised link to open. */
    val url: String,
    /** The full host as shown on the prompt, with the port when the link names one. */
    val displayHost: String,
    /** True when a host label is `xn--`. Always false in this port, which refuses those. */
    val isIdn: Boolean,
    /** True for this device or a private network address (loopback, private, link-local, `localhost`, `.local`). */
    val isLocalAddress: Boolean,
    /**
     * [isLocalAddress], and other ways to get there: an IPv4 address written as
     * IPv6, the shared range of carriers and VPNs (100.64.0.0/10), and a name of
     * one word, which is looked up on the local network. For the prompt's
     * warning only; the shared vectors pin [isLocalAddress].
     */
    val mayReachLocalNetwork: Boolean,
) {
    override fun equals(other: Any?) = other is PickUpLink && other.url == url &&
        other.displayHost == displayHost && other.isIdn == isIdn && other.isLocalAddress == isLocalAddress && other.mayReachLocalNetwork == mayReachLocalNetwork

    override fun hashCode() = url.hashCode()

    /** Never prints the link. */
    override fun toString() = "PickUpLink { .. }"
}

/** What [validateLink] decided. */
sealed interface LinkCheck {
    /** The link passed the check. Its toString never shows it. */
    class Ok(val link: PickUpLink) : LinkCheck {
        override fun toString() = "Ok { .. }"
    }

    /** The link is refused; [error] says why. */
    data class Refused(val error: LinkError) : LinkCheck
}

private class Refusal(val error: LinkError) : Exception(null, null, false, false)

private fun refuse(error: LinkError): Nothing = throw Refusal(error)

/** Checks text received from another device. */
fun validateLink(raw: String): LinkCheck = try {
    LinkCheck.Ok(check(raw))
} catch (r: Refusal) {
    LinkCheck.Refused(r.error)
}

private const val SPECIAL = "ftp file http https ws wss"
private const val ALNUM = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
private const val PATH_OK = "$ALNUM-._~!$&'()*+,;=:@/%"
private const val QUERY_OK = "$ALNUM-._~!$&()*+,;=:@/%?"
private const val FRAGMENT_OK = "$PATH_OK?"
private const val USERINFO_OK = "$ALNUM-._~!$&'()*+,%"

/** ASCII the url crate may percent-encode somewhere: each can grow to three characters. */
private const val MAY_GROW = "\"<>`{}^'|[]\\"

private fun check(raw: String): PickUpLink {
    // Rust: more than MAX_LINK_CHARS characters, then any whitespace or hidden character.
    if (raw.codePointCount(0, raw.length) > MAX_LINK_CHARS) refuse(LinkError.TOO_LONG)
    if (raw.any(::isRustWhitespace)) refuse(LinkError.HIDDEN_CHARACTER)
    // A lone surrogate (a code point in D800..DFFF here) cannot be in a Rust
    // string; refuse it as hidden.
    if (raw.codePoints().anyMatch { isHiddenOrMisleading(it) || it in 0xD800..0xDFFF }) {
        refuse(LinkError.HIDDEN_CHARACTER)
    }
    if (raw.any { it.code > 0x7E }) refuse(LinkError.UNSUPPORTED)

    // The scheme. With no valid `scheme:` the WHATWG parser needs a base URL,
    // and Rust passes none, so the parse fails.
    val colon = raw.indexOf(':')
    if (colon <= 0 || raw[0] !in ALNUM || raw[0].isDigit()) refuse(LinkError.MALFORMED)
    for (i in 1 until colon) if (raw[i] !in "$ALNUM+-.") refuse(LinkError.MALFORMED)
    val scheme = raw.substring(0, colon).lowercase()
    val rest = raw.substring(colon + 1)
    if (scheme != "http" && scheme != "https") {
        refuse(if (otherSchemeParses(scheme, rest, raw)) LinkError.SCHEME else LinkError.UNSUPPORTED)
    }
    if (!rest.startsWith("//") || rest.startsWith("///") || '\\' in rest) refuse(LinkError.UNSUPPORTED)

    val after = rest.substring(2)
    val authorityEnd = after.indexOfFirst { it == '/' || it == '?' || it == '#' }.let { if (it < 0) after.length else it }
    val authority = after.substring(0, authorityEnd)
    val tail = after.substring(authorityEnd)

    val at = authority.lastIndexOf('@')
    val credentials = if (at >= 0) authority.substring(0, at) else null
    val hostPort = authority.substring(at + 1)
    if (credentials != null && '@' in credentials) refuse(LinkError.UNSUPPORTED)

    val (host, local, wider, portText) = parseHost(hostPort)
    val port = portText?.let(::parsePort)
    val shownPort = port?.takeUnless { (scheme == "http" && it == 80) || (scheme == "https" && it == 443) }

    val normalisedTail = checkTail(tail)
    val hostAndPort = if (shownPort != null) "$host:$shownPort" else host
    val url = "$scheme://$hostAndPort$normalisedTail"

    if (credentials != null) {
        // Rust drops an empty user name and password ("https://@host/") and
        // accepts; this port refuses that rather than rewrite it.
        if (credentials.isEmpty() || credentials == ":") refuse(LinkError.UNSUPPORTED)
        val sep = credentials.indexOf(':')
        val user = if (sep < 0) credentials else credentials.substring(0, sep)
        val password = if (sep < 0) "" else credentials.substring(sep + 1)
        if (user.any { it !in USERINFO_OK } || password.any { it !in USERINFO_OK }) refuse(LinkError.UNSUPPORTED)
        // Rust checks the normalised length before the user name.
        val userinfo = user.length + (if (password.isEmpty()) 0 else 1 + password.length) + 1
        if (url.length + userinfo > MAX_LINK_CHARS) refuse(LinkError.TOO_LONG)
        refuse(LinkError.USERINFO)
    }
    // Only a name can be this long; an address in either form is short.
    if (host.length > MAX_HOST_CHARS) refuse(LinkError.TOO_LONG)
    if (url.length > MAX_LINK_CHARS) refuse(LinkError.TOO_LONG)
    return PickUpLink(url, hostAndPort, isIdn = false, isLocalAddress = local, mayReachLocalNetwork = local || wider)
}

/**
 * For a scheme other than http/https: true only when Rust's parse is sure to
 * succeed and stay within the length, so that Rust's answer is [LinkError.SCHEME].
 */
private fun otherSchemeParses(scheme: String, rest: String, raw: String): Boolean {
    val special = scheme in SPECIAL.split(' ')
    // An upper bound on the normalised length: every character that may be
    // percent-encoded grows by two, and a special URL may gain a "/".
    val bound = raw.length + 2 * raw.count { it in MAY_GROW } + (if (special) 1 else 0)
    if (bound > MAX_LINK_CHARS) return false
    if (!rest.startsWith("//")) {
        // A non-special URL without an authority never fails to parse. A
        // special one without `//` still needs a host, which may fail.
        return !special
    }
    if ('\\' in rest) return false
    val after = rest.substring(2)
    val end = after.indexOfFirst { it == '/' || it == '?' || it == '#' }.let { if (it < 0) after.length else it }
    val authority = after.substring(0, end)
    if (authority.isEmpty()) return !special || scheme == "file"
    if (authority.any { it !in "$ALNUM-." }) return false
    val labels = authority.split('.')
    if (labels.any { it.isEmpty() || it.lowercase().startsWith("xn--") }) return false
    // A last label starting with a letter is never read as a number.
    return labels.last()[0].isLetter()
}

/** [wider]: not local by [PickUpLink.isLocalAddress], but it may reach the local network. */
private data class ParsedHost(val host: String, val local: Boolean, val wider: Boolean, val port: String?)

private fun parseHost(hostPort: String): ParsedHost {
    if (hostPort.startsWith('[')) {
        val close = hostPort.indexOf(']')
        if (close < 0) refuse(LinkError.MALFORMED)
        val afterHost = hostPort.substring(close + 1)
        if (afterHost.isNotEmpty() && afterHost[0] != ':') refuse(LinkError.MALFORMED)
        val pieces = parseIpv6(hostPort.substring(1, close))
        return ParsedHost(
            "[" + serializeIpv6(pieces) + "]",
            isLocalIpv6(pieces),
            isLocalMappedIpv4(pieces),
            afterHost.takeIf { it.isNotEmpty() }?.substring(1),
        )
    }
    val sep = hostPort.indexOf(':')
    val text = if (sep < 0) hostPort else hostPort.substring(0, sep)
    val port = if (sep < 0) null else hostPort.substring(sep + 1)
    if (text.isEmpty()) refuse(LinkError.MALFORMED)
    val lower = text.lowercase()
    if (lower.any { it !in "abcdefghijklmnopqrstuvwxyz0123456789-." }) refuse(LinkError.UNSUPPORTED)
    val labels = lower.split('.')
    if (labels.any { it.isEmpty() }) refuse(LinkError.UNSUPPORTED)
    if (endsInANumber(labels.last())) {
        val ip = parseIpv4(labels)
        return ParsedHost(formatIpv4(ip), isLocalIpv4(ip), isSharedIpv4(ip), port)
    }
    if (labels.any { it.startsWith("xn--") }) refuse(LinkError.UNSUPPORTED)
    // A trailing dot is refused above, so a name with no dot is one word.
    return ParsedHost(lower, isLocalName(lower), '.' !in lower, port)
}

/** The WHATWG port: digits only, at most 65535 (leading zeros allowed). Empty means none. */
private fun parsePort(text: String): Int? {
    if (text.isEmpty()) return null
    var value = 0
    for (c in text) {
        if (c !in '0'..'9') refuse(LinkError.MALFORMED)
        value = value * 10 + (c - '0')
        if (value > 65535) refuse(LinkError.MALFORMED)
    }
    return value
}

/** Path, query and fragment: kept byte for byte if inside the subset, else refused. */
private fun checkTail(tail: String): String {
    val hash = tail.indexOf('#')
    val fragment = if (hash < 0) null else tail.substring(hash + 1)
    val beforeFragment = if (hash < 0) tail else tail.substring(0, hash)
    val question = beforeFragment.indexOf('?')
    val query = if (question < 0) null else beforeFragment.substring(question + 1)
    val path = if (question < 0) beforeFragment else beforeFragment.substring(0, question)

    checkPart(path, PATH_OK)
    for (segment in path.split('/')) {
        val dots = segment.lowercase().replace("%2e", ".")
        if (dots == "." || dots == "..") refuse(LinkError.UNSUPPORTED)
    }
    if (query != null) checkPart(query, QUERY_OK)
    if (fragment != null) checkPart(fragment, FRAGMENT_OK)
    return path.ifEmpty { "/" } + (query?.let { "?$it" } ?: "") + (fragment?.let { "#$it" } ?: "")
}

private fun checkPart(part: String, allowed: String) {
    var i = 0
    while (i < part.length) {
        val c = part[i]
        if (c !in allowed) refuse(LinkError.UNSUPPORTED)
        if (c == '%') {
            if (i + 2 >= part.length || !isHex(part[i + 1]) || !isHex(part[i + 2])) refuse(LinkError.UNSUPPORTED)
            i += 3
        } else {
            i++
        }
    }
}

private fun isHex(c: Char) = c in '0'..'9' || c in 'a'..'f' || c in 'A'..'F'

/** WHATWG "ends in a number": the last label is all digits, or `0x` and hex digits. */
private fun endsInANumber(last: String): Boolean =
    last.all { it in '0'..'9' } || (last.startsWith("0x") && last.substring(2).all(::isHex))

/** The WHATWG IPv4 parser, over labels that are known not to be empty. */
private fun parseIpv4(parts: List<String>): Long {
    if (parts.size > 4) refuse(LinkError.MALFORMED)
    val numbers = parts.map { ipv4Number(it) }
    val last = numbers.last()
    if (last >= 1L shl (8 * (5 - numbers.size))) refuse(LinkError.MALFORMED)
    var ip = last
    for ((i, n) in numbers.dropLast(1).withIndex()) {
        if (n > 255) refuse(LinkError.MALFORMED)
        ip += n shl (8 * (3 - i))
    }
    return ip
}

private fun ipv4Number(part: String): Long {
    var digits = part
    var radix = 10
    if (part.startsWith("0x")) {
        digits = part.substring(2)
        radix = 16
    } else if (part.length >= 2 && part.startsWith('0')) {
        digits = part.substring(1)
        radix = 8
    }
    if (digits.isEmpty()) return 0
    val ok = when (radix) {
        8 -> digits.all { it in '0'..'7' }
        10 -> digits.all { it in '0'..'9' }
        else -> digits.all(::isHex)
    }
    if (!ok) refuse(LinkError.MALFORMED)
    // Rust fails on more than u32; so does this, without overflowing a Long.
    var value = 0L
    for (c in digits) {
        value = value * radix + Character.digit(c, radix)
        if (value > 0xFFFF_FFFFL) refuse(LinkError.MALFORMED)
    }
    return value
}

private fun formatIpv4(ip: Long) = (3 downTo 0).joinToString(".") { ((ip shr (8 * it)) and 0xFF).toString() }

/** Rust's `is_loopback || is_private || is_link_local || is_unspecified`. */
private fun isLocalIpv4(ip: Long): Boolean {
    val a = (ip shr 24).toInt()
    val b = ((ip shr 16) and 0xFF).toInt()
    return a == 127 || a == 10 || (a == 172 && b in 16..31) || (a == 192 && b == 168) ||
        (a == 169 && b == 254) || ip == 0L
}

/** 100.64.0.0/10. */
private fun isSharedIpv4(ip: Long): Boolean = (ip shr 24) == 100L && ((ip shr 16) and 0xFF) in 64..127

/** `::ffff:a.b.c.d` whose IPv4 address is local or shared. */
private fun isLocalMappedIpv4(p: IntArray): Boolean {
    if ((0 until 5).any { p[it] != 0 } || p[5] != 0xffff) return false
    val ip = (p[6].toLong() shl 16) or p[7].toLong()
    return isLocalIpv4(ip) || isSharedIpv4(ip)
}

/** The WHATWG IPv6 parser without the embedded-IPv4 form (refused before this is called). */
private fun parseIpv6(text: String): IntArray {
    if ('.' in text) refuse(LinkError.UNSUPPORTED)
    if (text.any { !isHex(it) && it != ':' }) refuse(LinkError.MALFORMED)
    val pieces = IntArray(8)
    var piece = 0
    var compress = -1
    var i = 0
    if (text.length < 2) refuse(LinkError.MALFORMED)
    if (text[0] == ':') {
        if (text[1] != ':') refuse(LinkError.MALFORMED)
        i = 2
        piece = 1
        compress = 1
    }
    while (i < text.length) {
        if (piece == 8) refuse(LinkError.MALFORMED)
        if (text[i] == ':') {
            if (compress >= 0) refuse(LinkError.MALFORMED)
            i++
            piece++
            compress = piece
            continue
        }
        val start = i
        var value = 0
        while (i < text.length && i < start + 4 && isHex(text[i])) {
            value = value * 16 + Character.digit(text[i], 16)
            i++
        }
        if (i < text.length) {
            if (text[i] != ':') refuse(LinkError.MALFORMED)
            i++
            if (i == text.length) refuse(LinkError.MALFORMED)
        }
        pieces[piece] = value
        piece++
    }
    if (compress >= 0) {
        var swaps = piece - compress
        piece = 7
        while (piece != 0 && swaps > 0) {
            val other = compress + swaps - 1
            val t = pieces[piece]
            pieces[piece] = pieces[other]
            pieces[other] = t
            piece--
            swaps--
        }
    } else if (piece != 8) {
        refuse(LinkError.MALFORMED)
    }
    return pieces
}

/** The WHATWG IPv6 serializer: lower-case hex, the first longest run of two or more zeros as `::`. */
private fun serializeIpv6(pieces: IntArray): String {
    var bestStart = -1
    var bestLen = 1
    var i = 0
    while (i < 8) {
        if (pieces[i] == 0) {
            var j = i
            while (j < 8 && pieces[j] == 0) j++
            if (j - i > bestLen) {
                bestStart = i
                bestLen = j - i
            }
            i = j
        } else {
            i++
        }
    }
    val out = StringBuilder()
    i = 0
    while (i < 8) {
        if (i == bestStart) {
            out.append(if (i == 0) "::" else ":")
            i += bestLen
            continue
        }
        out.append(Integer.toHexString(pieces[i]))
        if (i < 7) out.append(':')
        i++
    }
    return out.toString()
}

/** Rust's check: loopback, unspecified, fc00::/7, fe80::/10. */
private fun isLocalIpv6(p: IntArray): Boolean {
    val loopback = (0 until 7).all { p[it] == 0 } && p[7] == 1
    val unspecified = p.all { it == 0 }
    return loopback || unspecified || (p[0] and 0xfe00) == 0xfc00 || (p[0] and 0xffc0) == 0xfe80
}

/** Names which reach this device or the local network (`is_local_name`). */
private fun isLocalName(domain: String): Boolean {
    val d = domain.trimEnd('.')
    return d == "localhost" || d.endsWith(".localhost") || d.endsWith(".local")
}
