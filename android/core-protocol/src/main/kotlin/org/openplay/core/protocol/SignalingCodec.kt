package org.openplay.core.protocol

import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject
import java.math.BigInteger

/** The text is not a message of the expected shape: dropped with no reply (`refused_by: parse`). */
class ParseException(message: String) : Exception(message)

/**
 * JSON text to and from [SignalingMessage], matching serde on the Rust side
 * (`#[serde(tag = "type", rename_all = "snake_case")]`, message.rs):
 *
 * - writes fields in Rust's declaration order with `type` first, so the text is
 *   byte for byte what Rust sends (`fixtures/protocol/messages.json`);
 * - reads `type` wherever it is in the object and ignores unknown fields;
 * - a missing `Option` is null, a missing `paired`, `files_only` or `data_channels` is false
 *   (`files_only` is also left out when false, as serde skips it);
 * - numbers must be plain non-negative integers within the Rust type's range;
 * - enum values are a closed, case-sensitive set, except an ability `action`
 *   (unknown reads as [AbilityAction.Unknown]) and deny `reason` (unknown or
 *   missing reads as [AbilityDenyReason.OTHER]).
 *
 * - a key repeated in any object is refused, as serde refuses a duplicate
 *   field. (serde accepts a repeated *unknown* key; Kotlin refuses that too.)
 *
 * Refused on purpose though Rust takes them: the `*_rust_quirk` cases of
 * fixtures/README.md (the array form `["ping",1]`, a struct as an array, an
 * enum action given as its index).
 */
object SignalingCodec {
    private val json = Json // strict defaults: no comments, no trailing commas, quoted keys.

    private const val U32_MAX = 4_294_967_295L
    private val U64_MAX = BigInteger("18446744073709551615")
    private val INTEGER = Regex("0|[1-9][0-9]*")

    /** Reads and validates one message: what the receiver does with each text frame. */
    fun read(text: String): SignalingMessage = decode(text).also { it.validate() }

    /** Parses one message. Does not check limits; call [validate] (or use [read]). */
    fun decode(text: String): SignalingMessage {
        val root = try {
            json.parseToJsonElement(text)
        } catch (e: SerializationException) {
            throw ParseException("not JSON: ${e.message}")
        }
        val o = root as? JsonObject ?: throw ParseException("a message must be a JSON object")
        refuseDuplicateKeys(text)
        return when (val type = o.str("type")) {
            "session_request" -> SignalingMessage.SessionRequest(
                senderId = o.str("sender_id"),
                displayName = o.str("display_name"),
                protocolVersion = o.u32("protocol_version"),
                capabilities = o.obj("capabilities").let { c ->
                    Capabilities(
                        videoCodecs = c.strings("video_codecs"),
                        audioCodecs = c.strings("audio_codecs"),
                        maxResolution = c.optObj("max_resolution")?.let { r ->
                            Resolution(r.u32("width"), r.u32("height"))
                        },
                        maxFramerate = c.optU32("max_framerate"),
                        supportsCursor = c.bool("supports_cursor"),
                    )
                },
                paired = o.boolOrFalse("paired"),
                filesOnly = o.boolOrFalse("files_only"),
            )
            "session_accept" -> SignalingMessage.SessionAccept(
                receiverId = o.str("receiver_id"),
                negotiated = o.obj("negotiated").let { n ->
                    NegotiatedParams(
                        videoCodec = n.str("video_codec"),
                        audioCodec = n.optStr("audio_codec"),
                        maxBitrateKbps = n.u32("max_bitrate_kbps"),
                        framerate = n.u32("framerate"),
                        screen = n.optObj("screen")?.let { r -> Resolution(r.u32("width"), r.u32("height")) },
                    )
                },
                dataChannels = o.boolOrFalse("data_channels"),
            )
            "session_reject" ->
                SignalingMessage.SessionReject(o.enumOf("reason", RejectReason.entries), o.optU32("wait_secs"))
            "pairing_challenge" -> SignalingMessage.PairingChallenge(o.str("receiver_pub_ecdh"))
            "pairing_response" -> SignalingMessage.PairingResponse(o.str("sender_pub_ecdh"), o.str("pin_proof"))
            "pairing_confirm" ->
                SignalingMessage.PairingConfirm(o.str("confirm"), o.str("receiver_cert_fingerprint"))
            "auth_challenge" -> SignalingMessage.AuthChallenge(o.str("nonce"))
            "auth_response" -> SignalingMessage.AuthResponse(o.str("nonce"), o.str("proof"))
            "auth_confirm" -> SignalingMessage.AuthConfirm(o.str("proof"))
            "sdp_offer" -> SignalingMessage.SdpOffer(o.str("sdp"))
            "sdp_answer" -> SignalingMessage.SdpAnswer(o.str("sdp"))
            "ice_candidate" -> SignalingMessage.IceCandidate(
                candidate = o.str("candidate"),
                sdpMid = o.optStr("sdp_mid"),
                sdpMlineIndex = o.optU32("sdp_mline_index"),
            )
            "ice_complete" -> SignalingMessage.IceComplete
            "bitrate_hint" ->
                SignalingMessage.BitrateHint(o.u32("target_kbps"), o.enumOf("reason", BitrateHintReason.entries))
            "ping" -> SignalingMessage.Ping(o.u64("timestamp_ms"))
            "pong" -> SignalingMessage.Pong(o.u64("timestamp_ms"), o.u64("receiver_timestamp_ms"))
            "session_end" -> SignalingMessage.SessionEnd(o.enumOf("reason", SessionEndReason.entries))
            "ability" -> SignalingMessage.Ability(AbilityMessage(o.str("kind"), o.abilityAction()))
            else -> throw ParseException("unknown type \"$type\"")
        }
    }

    /** The exact text Rust's `serde_json::to_string` gives for this message. */
    fun encode(message: SignalingMessage): String = buildJsonObject {
        when (message) {
            is SignalingMessage.SessionRequest -> {
                put("type", "session_request")
                put("sender_id", message.senderId)
                put("display_name", message.displayName)
                put("protocol_version", message.protocolVersion.toLong())
                putJsonObject("capabilities") {
                    val c = message.capabilities
                    putJsonArray("video_codecs") { c.videoCodecs.forEach { add(JsonPrimitive(it)) } }
                    putJsonArray("audio_codecs") { c.audioCodecs.forEach { add(JsonPrimitive(it)) } }
                    put(
                        "max_resolution",
                        c.maxResolution?.let { r ->
                            buildJsonObject {
                                put("width", r.width.toLong())
                                put("height", r.height.toLong())
                            }
                        } ?: JsonNull,
                    )
                    put("max_framerate", c.maxFramerate?.toLong())
                    put("supports_cursor", c.supportsCursor)
                }
                put("paired", message.paired)
                if (message.filesOnly) put("files_only", true)
            }
            is SignalingMessage.SessionAccept -> {
                put("type", "session_accept")
                put("receiver_id", message.receiverId)
                putJsonObject("negotiated") {
                    val n = message.negotiated
                    put("video_codec", n.videoCodec)
                    put("audio_codec", n.audioCodec)
                    put("max_bitrate_kbps", n.maxBitrateKbps.toLong())
                    put("framerate", n.framerate.toLong())
                    n.screen?.let { r ->
                        putJsonObject("screen") {
                            put("width", r.width.toLong())
                            put("height", r.height.toLong())
                        }
                    }
                }
                put("data_channels", message.dataChannels)
            }
            is SignalingMessage.SessionReject -> {
                put("type", "session_reject")
                put("reason", message.reason.wire)
                message.waitSecs?.let { put("wait_secs", it.toLong()) }
            }
            is SignalingMessage.PairingChallenge -> {
                put("type", "pairing_challenge")
                put("receiver_pub_ecdh", message.receiverPubEcdh)
            }
            is SignalingMessage.PairingResponse -> {
                put("type", "pairing_response")
                put("sender_pub_ecdh", message.senderPubEcdh)
                put("pin_proof", message.pinProof)
            }
            is SignalingMessage.PairingConfirm -> {
                put("type", "pairing_confirm")
                put("confirm", message.confirm)
                put("receiver_cert_fingerprint", message.receiverCertFingerprint)
            }
            is SignalingMessage.AuthChallenge -> {
                put("type", "auth_challenge")
                put("nonce", message.nonce)
            }
            is SignalingMessage.AuthResponse -> {
                put("type", "auth_response")
                put("nonce", message.nonce)
                put("proof", message.proof)
            }
            is SignalingMessage.AuthConfirm -> {
                put("type", "auth_confirm")
                put("proof", message.proof)
            }
            is SignalingMessage.SdpOffer -> {
                put("type", "sdp_offer")
                put("sdp", message.sdp)
            }
            is SignalingMessage.SdpAnswer -> {
                put("type", "sdp_answer")
                put("sdp", message.sdp)
            }
            is SignalingMessage.IceCandidate -> {
                put("type", "ice_candidate")
                put("candidate", message.candidate)
                put("sdp_mid", message.sdpMid)
                put("sdp_mline_index", message.sdpMlineIndex?.toLong())
            }
            SignalingMessage.IceComplete -> put("type", "ice_complete")
            is SignalingMessage.BitrateHint -> {
                put("type", "bitrate_hint")
                put("target_kbps", message.targetKbps.toLong())
                put("reason", message.reason.wire)
            }
            is SignalingMessage.Ping -> {
                put("type", "ping")
                put("timestamp_ms", u64(message.timestampMs))
            }
            is SignalingMessage.Pong -> {
                put("type", "pong")
                put("timestamp_ms", u64(message.timestampMs))
                put("receiver_timestamp_ms", u64(message.receiverTimestampMs))
            }
            is SignalingMessage.SessionEnd -> {
                put("type", "session_end")
                put("reason", message.reason.wire)
            }
            is SignalingMessage.Ability -> {
                put("type", "ability")
                put("kind", message.ability.kind)
                val action = message.ability.action
                put("action", action.wire)
                if (action is AbilityAction.Deny) put("reason", action.reason.wire)
            }
        }
    }.toString()

    /**
     * kotlinx keeps the last of a repeated key; serde refuses it ("duplicate
     * field"). The text is already known to be JSON here, so this pass only
     * follows objects, arrays and strings, and compares keys after escapes are
     * decoded (`"a\u005fb"` repeats `"a_b"`, as in serde).
     */
    private fun refuseDuplicateKeys(text: String) {
        val open = ArrayDeque<HashSet<String>?>() // a key set per object, null per array
        var expectKey = false
        var i = 0
        while (i < text.length) {
            when (text[i]) {
                '{' -> {
                    open.addLast(HashSet())
                    expectKey = true
                }
                '[' -> {
                    open.addLast(null)
                    expectKey = false
                }
                '}', ']' -> {
                    open.removeLastOrNull()
                    expectKey = false
                }
                ',' -> expectKey = open.lastOrNull() != null
                '"' -> {
                    val sb = StringBuilder()
                    i++
                    while (i < text.length && text[i] != '"') {
                        if (text[i] == '\\' && i + 1 < text.length) {
                            val e = text[i + 1]
                            if (e == 'u' && i + 5 < text.length) {
                                sb.append(text.substring(i + 2, i + 6).toInt(16).toChar())
                                i += 6
                                continue
                            }
                            sb.append(
                                when (e) {
                                    'b' -> '\b'
                                    'f' -> '\u000c'
                                    'n' -> '\n'
                                    'r' -> '\r'
                                    't' -> '\t'
                                    else -> e
                                },
                            )
                            i += 2
                        } else {
                            sb.append(text[i])
                            i++
                        }
                    }
                    if (expectKey) {
                        val key = sb.toString()
                        if (!open.last()!!.add(key)) throw ParseException("duplicate field `$key`")
                        expectKey = false
                    }
                }
            }
            i++
        }
    }

    private fun u64(value: ULong) = JsonPrimitive(BigInteger(value.toString()))

    // ── Typed field readers. Each refuses what serde refuses for that Rust type. ──

    private fun JsonObject.need(key: String): JsonElement =
        this[key] ?: throw ParseException("missing field `$key`")

    private fun JsonObject.str(key: String): String = asString(key, need(key))

    private fun JsonObject.optStr(key: String): String? =
        this[key]?.takeIf { it != JsonNull }?.let { asString(key, it) }

    private fun asString(key: String, e: JsonElement): String {
        val s = (e as? JsonPrimitive)?.takeIf { it.isString }?.content
            ?: throw ParseException("`$key` must be a string")
        // serde_json refuses a \uD800-style escape that is not half of a pair; Kotlin
        // would keep it. Refuse it the same way.
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (Character.isHighSurrogate(c)) {
                if (i + 1 >= s.length || !Character.isLowSurrogate(s[i + 1])) throw ParseException("`$key` has a lone surrogate")
                i += 2
            } else {
                if (Character.isLowSurrogate(c)) throw ParseException("`$key` has a lone surrogate")
                i += 1
            }
        }
        return s
    }

    private fun JsonObject.strings(key: String): List<String> {
        val a = need(key) as? JsonArray ?: throw ParseException("`$key` must be an array")
        return a.map { asString(key, it) }
    }

    private fun JsonObject.obj(key: String): JsonObject =
        need(key) as? JsonObject ?: throw ParseException("`$key` must be an object")

    private fun JsonObject.optObj(key: String): JsonObject? =
        this[key]?.takeIf { it != JsonNull }?.let { it as? JsonObject ?: throw ParseException("`$key` must be an object") }

    private fun JsonObject.bool(key: String): Boolean = asBool(key, need(key))

    /** `#[serde(default)] bool`: missing is false, but null is still refused. */
    private fun JsonObject.boolOrFalse(key: String): Boolean = this[key]?.let { asBool(key, it) } ?: false

    private fun asBool(key: String, e: JsonElement): Boolean {
        val p = e as? JsonPrimitive
        if (p == null || p.isString || p == JsonNull) throw ParseException("`$key` must be a boolean")
        return when (p.content) {
            "true" -> true
            "false" -> false
            else -> throw ParseException("`$key` must be a boolean")
        }
    }

    private fun integer(key: String, e: JsonElement, max: BigInteger): BigInteger {
        val p = e as? JsonPrimitive
        if (p == null || p.isString || p == JsonNull || !INTEGER.matches(p.content)) {
            throw ParseException("`$key` must be a non-negative integer")
        }
        val v = BigInteger(p.content)
        if (v > max) throw ParseException("`$key` is out of range")
        return v
    }

    private fun JsonObject.u32(key: String): UInt = integer(key, need(key), BigInteger.valueOf(U32_MAX)).toLong().toUInt()

    private fun JsonObject.optU32(key: String): UInt? =
        this[key]?.takeIf { it != JsonNull }?.let { integer(key, it, BigInteger.valueOf(U32_MAX)).toLong().toUInt() }

    private fun JsonObject.u64(key: String): ULong = integer(key, need(key), U64_MAX).toString().toULong()

    private fun <E : WireEnum> JsonObject.enumOf(key: String, values: List<E>): E {
        val s = str(key)
        return values.firstOrNull { it.wire == s } ?: throw ParseException("unknown `$key` \"$s\"")
    }

    private fun JsonObject.abilityAction(): AbilityAction = when (str("action")) {
        "request" -> AbilityAction.Request
        "grant" -> AbilityAction.Grant
        "stop" -> AbilityAction.Stop
        "deny" -> AbilityAction.Deny(
            // `#[serde(default)]` covers a missing reason only; a null is not a string.
            this["reason"]?.let { e ->
                val r = asString("reason", e)
                AbilityDenyReason.entries.firstOrNull { it.wire == r }
            } ?: AbilityDenyReason.OTHER,
        )
        else -> AbilityAction.Unknown
    }
}
