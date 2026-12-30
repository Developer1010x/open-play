package org.openplay.core.reach

/**
 * What the relay says before a pipe exists: one small JSON text frame each. After
 * [Paired] the connection carries binary frames only, and the relay does not look
 * into them. A port of `crates/net/openplay-reach/src/message.rs`; the JSON is
 * serde's externally tagged enum, read as serde_json reads it
 * (`fixtures/reach/messages.json`).
 */
sealed interface RelayMessage {
    /** The receiver is parked, and [id] is the ID to show. Not checked here. */
    data class Parked(val id: String, val ttlSecs: ULong) : RelayMessage {
        /** Never the ID: a message written to a log or an exception must not give it away. */
        override fun toString() = "Parked(id=<hidden>, ttlSecs=$ttlSecs)"
    }

    /** The other side is there. What follows is the pipe. The relay always sends `true`. */
    data class Paired(val value: Boolean) : RelayMessage

    /** The relay refused; [refusal] says why. */
    data class Error(val refusal: Refusal) : RelayMessage

    companion object {
        /**
         * Reads one control message, or null for anything serde would refuse. Like
         * serde: unknown fields inside `parked` are ignored, a repeated one is
         * refused, `parked` may also be a two-element array, and a refusal may also
         * be written `{"no":null}`.
         */
        fun decode(text: String): RelayMessage? = try {
            read(StrictJson.parse(text.toByteArray(Charsets.UTF_8)))
        } catch (_: JsonException) {
            null
        }

        fun encode(message: RelayMessage): String = when (message) {
            is Parked -> StringBuilder("{\"parked\":{\"id\":").also { StrictJson.quote(message.id, it) }
                .append(",\"ttl_secs\":").append(message.ttlSecs).append("}}").toString()
            is Paired -> "{\"paired\":${message.value}}"
            is Error -> "{\"error\":\"${message.refusal.wire}\"}"
        }

        private fun read(value: JsonValue): RelayMessage {
            val (variant, body) = variantOf(value)
            return when (variant) {
                "parked" -> parked(body)
                "paired" -> Paired((body as? JsonValue.Bool ?: throw JsonException()).value)
                "error" -> Error(refusal(body))
                else -> throw JsonException()
            }
        }

        /** An externally tagged enum: an object with exactly one key, or a bare string for a unit variant. */
        private fun variantOf(value: JsonValue): Pair<String, JsonValue?> = when (value) {
            is JsonValue.Obj -> value.entries.singleOrNull() ?: throw JsonException()
            is JsonValue.Str -> value.value to null
            else -> throw JsonException()
        }

        private fun parked(body: JsonValue?): Parked = when (body) {
            is JsonValue.Obj -> {
                val ids = body.all("id")
                val ttls = body.all("ttl_secs")
                if (ids.size != 1 || ttls.size != 1) throw JsonException()
                Parked(string(ids[0]), StrictJson.unsigned(ttls[0], ULong.MAX_VALUE))
            }
            is JsonValue.Arr -> {
                if (body.items.size != 2) throw JsonException()
                Parked(string(body.items[0]), StrictJson.unsigned(body.items[1], ULong.MAX_VALUE))
            }
            else -> throw JsonException()
        }

        private fun refusal(body: JsonValue?): Refusal {
            val (name, unit) = variantOf(body ?: throw JsonException())
            // `{"no":null}` is a unit variant written as a map; any other value is not.
            if (body is JsonValue.Obj && unit !is JsonValue.Null) throw JsonException()
            return Refusal.entries.firstOrNull { it.wire == name } ?: throw JsonException()
        }

        private fun string(value: JsonValue): String = (value as? JsonValue.Str)?.value ?: throw JsonException()
    }
}

/** Why the relay does not go on. */
enum class Refusal(val wire: String) {
    /** The ID is unknown, used, expired or malformed. The relay does not say which. */
    NO("no"),

    /** A limit was reached, or this address had too many wrong IDs. */
    BUSY("busy"),

    /** The parked receiver was not used in time, and must park again. */
    EXPIRED("expired"),
}

/** Sender to relay, the only message a client ever sends: `{"id":"XXXX-XXXX-XXX"}`. */
object ConnectRequest {
    /** The JSON text for this ID. */
    fun encode(id: ReachId): String = "{\"id\":\"${id.toText()}\"}"

    /** Reads the ID a sender sent, as the relay does. All ways of being wrong are null. */
    fun parse(json: String): ReachId? = try {
        val value = StrictJson.parse(json.toByteArray(Charsets.UTF_8)) as? JsonValue.Obj ?: throw JsonException()
        val ids = value.all("id")
        if (ids.size != 1) throw JsonException()
        ReachId.parse((ids[0] as? JsonValue.Str)?.value ?: throw JsonException())
    } catch (_: JsonException) {
        null
    }
}

/** The constants both ends share, from `message.rs`. */
object Relay {
    /** Where a receiver connects, to be given an ID. */
    const val PARK_PATH = "/park"

    /** Where a sender connects, to use an ID. */
    const val CONNECT_PATH = "/connect"

    /** The biggest frame relay and clients accept from each other. */
    const val MAX_FRAME_BYTES = 64 * 1024

    /** The longest time an ID may be valid. A relay which says more is not believed. */
    const val MAX_ID_TTL_SECS = 24L * 60 * 60

    /** How often the relay pings a parked receiver, unless its operator changes it. */
    const val PING_INTERVAL_SECS = 30L
}
