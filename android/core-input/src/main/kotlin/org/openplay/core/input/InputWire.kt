package org.openplay.core.input

import org.openplay.core.abilities.InputEvent
import kotlin.math.abs
import kotlin.math.floor

/**
 * The messages on the `input` data channel, byte for byte as
 * `crates/abilities/openplay-abilities/src/input/wire.rs` writes and reads
 * them; `fixtures/input/wire.json` pins both. One data channel message is one
 * of these, big-endian, with an exact length:
 *
 * | kind | bytes | message |
 * |---|---|---|
 * | `0x01` | 4 | key: code `u16`, then `0` released or `1` pressed |
 * | `0x02` | 4 | button: code `u16`, then `0` or `1` |
 * | `0x03` | 5 | pointer motion: `dx`, `dy` as `i16` in 1/64 pixel |
 * | `0x04` | 5 | scroll: `dx`, `dy` as `i16` in 1/64 pixel, the sign of the fingers' motion |
 * | `0x05` | 1 | heartbeat, every [HEARTBEAT_INTERVAL_MS] while nothing else is sent |
 * | `0x06` | 1 | release everything held |
 *
 * No floats on the wire, so a NaN cannot be sent. Nothing here logs.
 */
object InputWire {
    const val LABEL: String = "input"

    /** One fifth of the host's 10 s silence limit (`InputConfig::watchdog_end_ms`). */
    const val HEARTBEAT_INTERVAL_MS: Long = 2_000
    const val UNITS_PER_PIXEL: Double = 64.0
    const val MAX_MESSAGE_BYTES: Int = 5

    /** Heartbeats and release-alls the host accepts per [InputLimits.WINDOW_MS]; more closes the channel. */
    const val MAX_CONTROL_PER_WINDOW: Int = 8

    internal const val KEY = 0x01
    internal const val BUTTON = 0x02
    internal const val MOTION = 0x03
    internal const val SCROLL = 0x04
    internal const val HEARTBEAT = 0x05
    internal const val RELEASE_ALL = 0x06

    /** Why an event cannot be put on the wire (`EncodeError`). The sender drops it. */
    enum class EncodeError(val rustName: String) { CODE_TOO_LARGE("code_too_large"), NOT_FINITE("not_finite") }

    /** What [encode] made of one event: its bytes, or why it cannot be sent. */
    sealed interface Encoded {
        class Bytes(val bytes: ByteArray) : Encoded {
            override fun toString(): String = "Bytes(${bytes.size})"
        }

        data class Refused(val error: EncodeError) : Encoded
    }

    /** [v] in wire units: clamped to [max] pixels, rounded half away from zero (Rust's `to_units`). */
    internal fun toUnits(v: Double, max: Double): Int? {
        if (!v.isFinite()) return null
        val c = v.coerceIn(-max, max)
        val q = floor(abs(c) * UNITS_PER_PIXEL + 0.5).toInt()
        return if (c < 0.0) -q else q
    }

    private fun code(kind: Int, code: Int, pressed: Boolean): Encoded {
        // Rust's u32 read unsigned: anything above u16 does not fit.
        if (code !in 0..0xFFFF) return Encoded.Refused(EncodeError.CODE_TOO_LARGE)
        return Encoded.Bytes(byteArrayOf(kind.toByte(), (code shr 8).toByte(), code.toByte(), if (pressed) 1 else 0))
    }

    private fun pair(kind: Int, dx: Double, dy: Double, max: Double): Encoded {
        val x = toUnits(dx, max) ?: return Encoded.Refused(EncodeError.NOT_FINITE)
        val y = toUnits(dy, max) ?: return Encoded.Refused(EncodeError.NOT_FINITE)
        return Encoded.Bytes(byteArrayOf(kind.toByte(), (x shr 8).toByte(), x.toByte(), (y shr 8).toByte(), y.toByte()))
    }

    /** The message for one captured event (`encode_event`). */
    fun encode(input: OutboundInput): Encoded = when (val e = input.event) {
        is InputEvent.Key -> code(KEY, e.code, e.pressed)
        is InputEvent.Button -> code(BUTTON, e.code, e.pressed)
        is InputEvent.PointerMotion -> pair(MOTION, e.dx, e.dy, InputLimits.MAX_MOTION_PER_EVENT)
        is InputEvent.Scroll -> pair(SCROLL, e.dx, e.dy, InputLimits.MAX_SCROLL_PER_EVENT)
    }

    /** The heartbeat message. */
    fun heartbeat(): ByteArray = byteArrayOf(HEARTBEAT.toByte())

    /** The release-everything message. */
    fun releaseAll(): ByteArray = byteArrayOf(RELEASE_ALL.toByte())
}

/** Why a message is not this protocol (`InputWireError`). Close the channel. */
enum class InputWireError(val rustName: String) {
    EMPTY("empty"),
    UNKNOWN_KIND("unknown_kind"),
    BAD_LENGTH("bad_length"),
    BAD_FLAG("bad_flag"),
    TOO_MANY_CONTROL("too_many_control"),
}

/** One message read off the channel (`InputMessage`). */
sealed interface InputMessage {
    /** An untrusted event from the other device. Never log it. */
    class Event(val event: InputEvent) : InputMessage {
        override fun equals(other: Any?): Boolean = other is Event && other.event == event
        override fun hashCode(): Int = event.hashCode()
        override fun toString(): String = "Event { .. }"
    }

    /** The other device is still there. Counted against the control-message limit. */
    data object Heartbeat : InputMessage

    /** Release everything held. Counted against the control-message limit. */
    data object ReleaseAll : InputMessage

    /** Not this protocol: close the channel. */
    data class Broken(val error: InputWireError) : InputMessage
}

/** The receiving end of one `input` channel (`InputReader`): counts heartbeats in fixed windows. */
class InputReader(now: Long) {
    private var windowStart = now
    private var control = 0

    /**
     * Reads one channel message. The length and the pressed flag must be exact; heartbeats and release-all are
     * counted in fixed windows, and too many give [InputMessage.Broken].
     */
    fun read(message: ByteArray, now: Long): InputMessage {
        if (message.isEmpty()) return InputMessage.Broken(InputWireError.EMPTY)
        val kind = message[0].toInt() and 0xFF
        val want = when (kind) {
            InputWire.KEY, InputWire.BUTTON -> 4
            InputWire.MOTION, InputWire.SCROLL -> 5
            InputWire.HEARTBEAT, InputWire.RELEASE_ALL -> 1
            else -> return InputMessage.Broken(InputWireError.UNKNOWN_KIND)
        }
        if (message.size != want) return InputMessage.Broken(InputWireError.BAD_LENGTH)
        fun u16(i: Int) = ((message[i].toInt() and 0xFF) shl 8) or (message[i + 1].toInt() and 0xFF)
        fun i16(i: Int) = ((message[i].toInt() shl 8) or (message[i + 1].toInt() and 0xFF)).toShort().toDouble() / InputWire.UNITS_PER_PIXEL
        return when (kind) {
            InputWire.KEY, InputWire.BUTTON -> {
                val pressed = when (message[3].toInt()) {
                    0 -> false
                    1 -> true
                    else -> return InputMessage.Broken(InputWireError.BAD_FLAG)
                }
                InputMessage.Event(if (kind == InputWire.KEY) InputEvent.Key(u16(1), pressed) else InputEvent.Button(u16(1), pressed))
            }
            InputWire.MOTION -> InputMessage.Event(InputEvent.PointerMotion(i16(1), i16(3)))
            InputWire.SCROLL -> InputMessage.Event(InputEvent.Scroll(i16(1), i16(3)))
            else -> {
                // Rust's `since`: a clock that went back counts as no time passed.
                if (now > windowStart && now - windowStart >= InputLimits.WINDOW_MS) {
                    windowStart = now
                    control = 0
                }
                control += 1
                if (control > InputWire.MAX_CONTROL_PER_WINDOW) return InputMessage.Broken(InputWireError.TOO_MANY_CONTROL)
                if (kind == InputWire.HEARTBEAT) InputMessage.Heartbeat else InputMessage.ReleaseAll
            }
        }
    }

    override fun toString(): String = "InputReader { .. }"
}
