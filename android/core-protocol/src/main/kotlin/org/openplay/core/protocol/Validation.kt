package org.openplay.core.protocol

// Limits and checks from `crates/core/openplay-protocol/src/message.rs`
// (`validate`, `check_name`, `check_ability_kind`). Error texts are Rust's, word
// for word, so a log reads the same on both ends.

/** Maximum length of an identifier or display name, in code points. */
const val MAX_NAME_CHARS = 64

/** Maximum size of an SDP blob, in UTF-8 bytes. */
const val MAX_SDP_BYTES = 16 * 1024

/** Maximum size of an ICE candidate line, in bytes. */
const val MAX_CANDIDATE_BYTES = 1024

/** Maximum size of a pairing or authentication blob, in bytes. */
const val MAX_PROOF_BYTES = 1024

/** Highest allowed `sdp_mline_index` of an ICE candidate. */
const val MAX_MLINE_INDEX: UInt = 8u

/** Smallest and largest side of a receiver's screen, in pixels. */
const val MIN_SCREEN_SIDE: UInt = 128u
const val MAX_SCREEN_SIDE: UInt = 16384u

/** Maximum length of an ability name, in bytes. */
const val MAX_ABILITY_KIND_BYTES = 32

/** Maximum number of codec names in one capability list. */
const val MAX_CODECS = 16

/** The longest wait a receiver gives after a refused try, in seconds, and the most a sender shows for `wait_secs`. */
const val MAX_WAIT_SECS = 120

/** Maximum length of a codec name, in code points. */
const val MAX_CODEC_CHARS = 32

/** The base data channel's label; refused as an ability `kind`. */
const val RESERVED_ABILITY_KIND = "openplay"

/** A message, or a name, that breaks a limit. The message is Rust's `ValidationError` text. */
class ValidationException(message: String) : Exception(message)

/**
 * Checks that all fields are within their limits. Call it right after
 * [SignalingCodec.decode], before acting on a message.
 *
 * @throws ValidationException with Rust's error text.
 */
fun SignalingMessage.validate() {
    when (this) {
        is SignalingMessage.SessionRequest -> {
            checkName("sender_id", senderId)
            checkName("display_name", displayName)
            checkCodecs("video_codecs", capabilities.videoCodecs)
            checkCodecs("audio_codecs", capabilities.audioCodecs)
        }
        is SignalingMessage.SessionAccept -> {
            checkName("receiver_id", receiverId)
            val sides = MIN_SCREEN_SIDE..MAX_SCREEN_SIDE
            negotiated.screen?.let {
                if (it.width !in sides || it.height !in sides) {
                    throw ValidationException("screen sides must be $MIN_SCREEN_SIDE to $MAX_SCREEN_SIDE pixels")
                }
            }
        }
        is SignalingMessage.SdpOffer -> checkLen("sdp", utf8Len(sdp), MAX_SDP_BYTES)
        is SignalingMessage.SdpAnswer -> checkLen("sdp", utf8Len(sdp), MAX_SDP_BYTES)
        is SignalingMessage.IceCandidate -> {
            checkLen("candidate", utf8Len(candidate), MAX_CANDIDATE_BYTES)
            // The line goes to the WebRTC stack as is, so it must look like one.
            if (!candidate.startsWith("candidate:") || !candidate.all { it.code in 0x20..0x7e }) {
                throw ValidationException("candidate must start with \"candidate:\" and be printable ASCII")
            }
            if (sdpMlineIndex != null && sdpMlineIndex > MAX_MLINE_INDEX) {
                throw ValidationException("sdp_mline_index must be at most $MAX_MLINE_INDEX")
            }
            if (sdpMid != null) checkLen("sdp_mid", utf8Len(sdpMid), MAX_NAME_CHARS)
        }
        is SignalingMessage.PairingChallenge ->
            checkLen("receiver_pub_ecdh", utf8Len(receiverPubEcdh), MAX_PROOF_BYTES)
        is SignalingMessage.PairingResponse -> {
            checkLen("sender_pub_ecdh", utf8Len(senderPubEcdh), MAX_PROOF_BYTES)
            checkLen("pin_proof", utf8Len(pinProof), MAX_PROOF_BYTES)
        }
        is SignalingMessage.PairingConfirm -> {
            checkLen("confirm", utf8Len(confirm), MAX_PROOF_BYTES)
            checkLen("receiver_cert_fingerprint", utf8Len(receiverCertFingerprint), MAX_PROOF_BYTES)
        }
        is SignalingMessage.AuthChallenge -> checkLen("nonce", utf8Len(nonce), MAX_PROOF_BYTES)
        is SignalingMessage.AuthResponse -> {
            checkLen("nonce", utf8Len(nonce), MAX_PROOF_BYTES)
            checkLen("proof", utf8Len(proof), MAX_PROOF_BYTES)
        }
        is SignalingMessage.AuthConfirm -> checkLen("proof", utf8Len(proof), MAX_PROOF_BYTES)
        is SignalingMessage.Ability -> checkAbilityKind(ability.kind)
        SignalingMessage.IceComplete,
        is SignalingMessage.SessionReject,
        is SignalingMessage.BitrateHint,
        is SignalingMessage.Ping,
        is SignalingMessage.Pong,
        is SignalingMessage.SessionEnd,
        -> Unit
    }
}

/**
 * Characters which draw nothing or change how the text around them is drawn
 * (`is_hidden_or_misleading`, message.rs). `cp` is a Unicode code point.
 */
fun isHiddenOrMisleading(cp: Int): Boolean =
    isControl(cp) ||
        cp == 0x00AD || cp == 0x061C || cp == 0x180E ||
        cp in 0x200B..0x200F ||
        cp in 0x2028..0x202E ||
        cp in 0x2060..0x206F ||
        cp == 0xFEFF || cp in 0xFFF9..0xFFFB ||
        cp in 0xE000..0xF8FF ||
        cp in 0xE0000..0xE007F ||
        cp in 0xF0000..0x10FFFF

/** Rust's `char::is_control`: general category Cc, a fixed set. */
private fun isControl(cp: Int): Boolean = cp in 0x00..0x1F || cp in 0x7F..0x9F

/**
 * Rust's `char::is_whitespace`, the Unicode White_Space property, written out
 * so it does not depend on the JVM's Unicode tables or on Kotlin's `trim()`.
 */
private fun isRustWhitespace(cp: Int): Boolean =
    cp in 0x09..0x0D || cp == 0x20 || cp == 0x85 || cp == 0xA0 || cp == 0x1680 ||
        cp in 0x2000..0x200A || cp == 0x2028 || cp == 0x2029 || cp == 0x202F ||
        cp == 0x205F || cp == 0x3000

/**
 * Rejects a name which is empty, too long, has no visible character, or has
 * hidden characters. Length is in code points, not UTF-16 units. Never trims or
 * rewrites the name: it accepts or refuses.
 *
 * @throws ValidationException with Rust's error text.
 */
fun checkName(field: String, value: String) {
    if (value.isEmpty()) throw ValidationException("$field must not be empty")
    val chars = value.codePointCount(0, value.length)
    if (chars > MAX_NAME_CHARS) {
        throw ValidationException("$field must be at most $MAX_NAME_CHARS characters, got $chars")
    }
    // A lone surrogate (0xD800..0xDFFF) cannot be in a Rust string at all; one
    // in a locally built Kotlin string is refused here as hidden.
    if (value.codePoints().anyMatch { isHiddenOrMisleading(it) || it in 0xD800..0xDFFF }) {
        throw ValidationException(
            "$field must not contain control, bidi, zero-width or other hidden characters",
        )
    }
    if (value.codePoints().allMatch { isRustWhitespace(it) }) {
        throw ValidationException("$field must have a visible character")
    }
}

/**
 * Checks an ability name: `a-z`, `0-9` and `_`, starting with a letter, at most
 * [MAX_ABILITY_KIND_BYTES] long, and not [RESERVED_ABILITY_KIND].
 *
 * @throws ValidationException with Rust's error text.
 */
fun checkAbilityKind(kind: String) {
    checkLen("kind", utf8Len(kind), MAX_ABILITY_KIND_BYTES)
    if (kind == RESERVED_ABILITY_KIND) {
        throw ValidationException("kind must not be \"$RESERVED_ABILITY_KIND\", the base channel's name")
    }
    val ok = kind.isNotEmpty() && kind[0] in 'a'..'z' &&
        kind.all { it in 'a'..'z' || it in '0'..'9' || it == '_' }
    if (!ok) {
        throw ValidationException("kind must be lowercase letters, digits and '_', starting with a letter")
    }
}

private fun checkLen(field: String, len: Int, max: Int) {
    if (len > max) throw ValidationException("$field must be at most $max bytes, got $len")
}

private fun checkCodecs(field: String, codecs: List<String>) {
    if (codecs.size > MAX_CODECS) {
        throw ValidationException("$field must list at most $MAX_CODECS codecs, got ${codecs.size}")
    }
    for (codec in codecs) {
        val chars = codec.codePointCount(0, codec.length)
        if (chars > MAX_CODEC_CHARS) {
            throw ValidationException("$field entries must be at most $MAX_CODEC_CHARS characters, got $chars")
        }
    }
}

/**
 * Length in UTF-8 bytes, as Rust's `str::len`. A lone surrogate cannot come off
 * the wire ([SignalingCodec] refuses it); counted as 3 bytes if built locally.
 */
internal fun utf8Len(s: String): Int {
    var n = 0
    var i = 0
    while (i < s.length) {
        val cp = s.codePointAt(i)
        n += when {
            cp < 0x80 -> 1
            cp < 0x800 -> 2
            cp < 0x10000 -> 3
            else -> 4
        }
        i += Character.charCount(cp)
    }
    return n
}
