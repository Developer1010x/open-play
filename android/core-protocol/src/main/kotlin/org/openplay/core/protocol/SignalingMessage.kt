package org.openplay.core.protocol

/**
 * The wire protocol version. Mirrors `PROTOCOL_VERSION` in
 * `crates/core/openplay-common/src/lib.rs`; the files in `fixtures/protocol/` record it,
 * and the fixture tests fail if the two drift.
 */
const val PROTOCOL_VERSION: UInt = 3u

/**
 * Every signaling message, as `SignalingMessage` in
 * `crates/core/openplay-protocol/src/message.rs`. Field order in each class is
 * the order serde writes them, which [SignalingCodec.encode] keeps.
 *
 * Rust `u32` is [UInt] and `u64` is [ULong], so a value Rust refuses cannot be
 * built here either.
 */
sealed interface SignalingMessage {
    // ── Session negotiation ──
    data class SessionRequest(
        val senderId: String,
        val displayName: String,
        val protocolVersion: UInt,
        val capabilities: Capabilities,
        /** The sender already has a saved secret for this receiver. Missing reads as false. */
        val paired: Boolean = false,
    ) : SignalingMessage

    data class SessionAccept(
        val receiverId: String,
        val negotiated: NegotiatedParams,
        /** The receiver can carry data channels. Missing reads as false. */
        val dataChannels: Boolean = false,
    ) : SignalingMessage

    data class SessionReject(val reason: RejectReason) : SignalingMessage

    // ── Pairing: the approval code. SPAKE2 messages go in the `*PubEcdh` fields. ──
    data class PairingChallenge(val receiverPubEcdh: String) : SignalingMessage

    data class PairingResponse(val senderPubEcdh: String, val pinProof: String) : SignalingMessage

    data class PairingConfirm(val confirm: String, val receiverCertFingerprint: String) : SignalingMessage

    // ── Authentication (later connections) ──
    data class AuthChallenge(val nonce: String) : SignalingMessage

    data class AuthResponse(val nonce: String, val proof: String) : SignalingMessage

    data class AuthConfirm(val proof: String) : SignalingMessage

    // ── WebRTC signaling ──
    data class SdpOffer(val sdp: String) : SignalingMessage

    data class SdpAnswer(val sdp: String) : SignalingMessage

    data class IceCandidate(
        val candidate: String,
        val sdpMid: String?,
        val sdpMlineIndex: UInt?,
    ) : SignalingMessage

    data object IceComplete : SignalingMessage

    // ── Session control ──
    data class BitrateHint(val targetKbps: UInt, val reason: BitrateHintReason) : SignalingMessage

    data class Ping(val timestampMs: ULong) : SignalingMessage

    data class Pong(val timestampMs: ULong, val receiverTimestampMs: ULong) : SignalingMessage

    data class SessionEnd(val reason: SessionEndReason) : SignalingMessage

    // ── Abilities (protocol v3): the one Ability-family message ──
    data class Ability(val ability: AbilityMessage) : SignalingMessage
}

/** Which family of the v3 envelope a message belongs to (`Family` in message.rs). */
enum class Family { SESSION, ABILITY }

val SignalingMessage.family: Family
    get() = if (this is SignalingMessage.Ability) Family.ABILITY else Family.SESSION

/** What the sender says it supports, sent with the session request. */
data class Capabilities(
    val videoCodecs: List<String>,
    val audioCodecs: List<String>,
    val maxResolution: Resolution?,
    val maxFramerate: UInt?,
    val supportsCursor: Boolean,
)

data class Resolution(val width: UInt, val height: UInt)

/** Parameters agreed between sender and receiver. */
data class NegotiatedParams(
    val videoCodec: String,
    val audioCodec: String?,
    val maxBitrateKbps: UInt,
    val framerate: UInt,
    /** The receiver's screen in pixels, held sideways. Left off the wire when null, as Rust does. */
    val screen: Resolution? = null,
)

/** A closed set of snake_case values on the wire. */
interface WireEnum {
    val wire: String
}

enum class RejectReason(override val wire: String) : WireEnum {
    BUSY("busy"),
    VERSION_MISMATCH("version_mismatch"),
    NO_COMPATIBLE_CODECS("no_compatible_codecs"),
    NOT_PAIRED("not_paired"),
    DENIED("denied"),

    /** Approval code did not match. */
    WRONG_CODE("wrong_code"),
}

enum class BitrateHintReason(override val wire: String) : WireEnum {
    PACKET_LOSS("packet_loss"),
    HIGH_RTT("high_rtt"),
    RECOVERY("recovery"),
}

enum class SessionEndReason(override val wire: String) : WireEnum {
    USER_STOPPED("user_stopped"),
    ERROR("error"),
    TIMEOUT("timeout"),
    NETWORK_LOST("network_lost"),
}

/**
 * One step in asking for an ability. `kind` is a string, not an enum, so a name
 * from a newer peer still parses and can be answered `unsupported`.
 */
data class AbilityMessage(val kind: String, val action: AbilityAction) {
    /**
     * The answer of a device that cannot do this ability: a request is denied as
     * unsupported. Grant, deny, stop and unknown actions get no answer.
     */
    fun unsupportedReply(): SignalingMessage? =
        if (action == AbilityAction.Request) {
            SignalingMessage.Ability(AbilityMessage(kind, AbilityAction.Deny(AbilityDenyReason.UNSUPPORTED)))
        } else {
            null
        }
}

sealed interface AbilityAction {
    val wire: String

    data object Request : AbilityAction {
        override val wire = "request"
    }

    data object Grant : AbilityAction {
        override val wire = "grant"
    }

    /** A deny with no reason, or one this build does not know, reads as [AbilityDenyReason.OTHER]. */
    data class Deny(val reason: AbilityDenyReason = AbilityDenyReason.OTHER) : AbilityAction {
        override val wire = "deny"
    }

    data object Stop : AbilityAction {
        override val wire = "stop"
    }

    /** An action from a newer peer. Read, then ignored. Never sent by this build. */
    data object Unknown : AbilityAction {
        override val wire = "unknown"
    }
}

enum class AbilityDenyReason(override val wire: String) : WireEnum {
    DENIED("denied"),
    BUSY("busy"),
    UNSUPPORTED("unsupported"),
    OTHER("other"),
}
