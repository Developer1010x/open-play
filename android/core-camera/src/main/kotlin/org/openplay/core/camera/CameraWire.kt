package org.openplay.core.camera

/**
 * The messages on the `camera` data channel, byte for byte as
 * `crates/abilities/openplay-abilities/src/camera_link/wire.rs` writes and
 * reads them; `fixtures/camera/wire.json` pins both.
 *
 * After the computer granted Camera (the `ability` request on signaling), the
 * phone opens the channel and sends **start** with its parameters; the
 * computer answers **started** or **stop**. Frames follow, each one H.264
 * access unit as a length and then data messages. Either side may send
 * **stop** at any time, and a stop is obeyed whatever its code.
 *
 * | kind | from | bytes | message |
 * |---|---|---|---|
 * | `0x01` | phone | 12 | start: version `1`, codec `1` (H.264), width `u16`, height `u16`, fps `u8`, bit rate `u32` |
 * | `0x02` | computer | 1 | started |
 * | `0x03` | either | 2 | stop: a [StopCode] |
 * | `0x04` | phone | 5 | frame: the access unit's length `u32` |
 * | `0x05` | phone | 2..=16384 | frame data: the next up to 16383 bytes |
 */
object CameraWire {
    const val LABEL: String = "camera"
    const val MAX_MESSAGE_BYTES: Int = 16 * 1024
    private const val MAX_DATA_BYTES = MAX_MESSAGE_BYTES - 1

    internal const val START = 0x01
    internal const val STARTED = 0x02
    internal const val STOP = 0x03
    internal const val FRAME = 0x04
    internal const val DATA = 0x05
    internal const val VERSION = 1
    internal const val CODEC_H264 = 1

    /** The **start** message for these parameters. */
    fun start(p: StreamParams): ByteArray = byteArrayOf(
        START.toByte(), VERSION.toByte(), CODEC_H264.toByte(),
        (p.width shr 8).toByte(), p.width.toByte(),
        (p.height shr 8).toByte(), p.height.toByte(),
        p.fps.toByte(),
        (p.bitrateKbps shr 24).toByte(), (p.bitrateKbps shr 16).toByte(), (p.bitrateKbps shr 8).toByte(), p.bitrateKbps.toByte(),
    )

    /** The **started** message. */
    fun started(): ByteArray = byteArrayOf(STARTED.toByte())

    /** The **stop** message with this code. */
    fun stop(code: StopCode): ByteArray = byteArrayOf(STOP.toByte(), code.wire.toByte())

    /** The messages for one access unit, or none if it is empty or over [maxFrameBytes]. */
    fun frame(frame: Frame, maxFrameBytes: Int): List<ByteArray> {
        val b = frame.bytes()
        if (b.isEmpty() || b.size > maxFrameBytes) return emptyList()
        val n = b.size
        val out = ArrayList<ByteArray>(2 + n / MAX_DATA_BYTES)
        out += byteArrayOf(FRAME.toByte(), (n shr 24).toByte(), (n shr 16).toByte(), (n shr 8).toByte(), n.toByte())
        var at = 0
        while (at < n) {
            val len = minOf(MAX_DATA_BYTES, n - at)
            val m = ByteArray(len + 1)
            m[0] = DATA.toByte()
            System.arraycopy(b, at, m, 1, len)
            out += m
            at += len
        }
        return out
    }

    /** Reads one message on the phone's side. Stateless. */
    fun readFromComputer(m: ByteArray): FromComputer {
        if (m.isEmpty()) return FromComputer.Broken(CameraWireError.EMPTY)
        if (m.size > MAX_MESSAGE_BYTES) return FromComputer.Broken(CameraWireError.TOO_LARGE)
        return when (m[0].toInt() and 0xFF) {
            STARTED -> if (m.size == 1) FromComputer.Started else FromComputer.Broken(CameraWireError.BAD_LENGTH)
            STOP -> if (m.size == 2) FromComputer.Stop(StopCode.fromByte(m[1])) else FromComputer.Broken(CameraWireError.BAD_LENGTH)
            START, FRAME, DATA -> FromComputer.Broken(CameraWireError.WRONG_SIDE)
            else -> FromComputer.Broken(CameraWireError.UNKNOWN_KIND)
        }
    }
}

/** Why a side stopped, on the wire (`StopCode`). An unknown byte reads as [OTHER]; the stop is obeyed. */
enum class StopCode(val wire: Int, val rustName: String) {
    OTHER(0, "other"),
    STOPPED(1, "stopped"),
    REVOKED(2, "revoked"),
    STALLED(3, "stalled"),
    MISBEHAVING(4, "misbehaving"),
    DEVICE_FAILED(5, "device_failed"),
    BAD_PARAMS(6, "bad_params"),
    NOT_ALLOWED(7, "not_allowed"),
    ;

    companion object {
        fun fromByte(b: Byte): StopCode = entries.firstOrNull { it.wire == (b.toInt() and 0xFF) && it != OTHER } ?: OTHER

        /** The code for a share or session that ended here (`StopCode::for_reason`). */
        fun forReason(why: StopReason): StopCode = when (why) {
            StopReason.STOPPED -> STOPPED
            StopReason.DENIED -> NOT_ALLOWED
            StopReason.SESSION_ENDED, StopReason.REVOKED -> REVOKED
            StopReason.STALLED -> STALLED
            StopReason.MISBEHAVING -> MISBEHAVING
            StopReason.DEVICE_FAILED -> DEVICE_FAILED
        }
    }
}

/** Why a message is not this protocol (`CameraWireError`). Close the channel. */
enum class CameraWireError(val rustName: String) {
    EMPTY("empty"),
    TOO_LARGE("too_large"),
    UNKNOWN_KIND("unknown_kind"),
    WRONG_SIDE("wrong_side"),
    BAD_LENGTH("bad_length"),
    BAD_VERSION("bad_version"),
    BAD_FRAME_LENGTH("bad_frame_length"),
    DATA_WITHOUT_FRAME("data_without_frame"),
    INSIDE_FRAME("inside_frame"),
    OVERRUN("overrun"),
    FRAME_BEFORE_START("frame_before_start"),
}

/** The numbers of a start message. Untrusted until [params] checks them. */
data class StartRequest(val codec: Int, val width: Int, val height: Int, val fps: Int, val bitrateKbps: Long) {
    /** The rule broken, or null when [params] would accept these (only codec 1, H.264, exists). */
    fun check(): ParamError? =
        if (codec != CameraWire.CODEC_H264) ParamError.CODEC else StreamParams.check("h264", width.toLong(), height.toLong(), fps.toLong(), bitrateKbps)

    /** @throws ParamException with the rule broken. */
    fun params(): StreamParams {
        check()?.let { throw ParamException(it) }
        return StreamParams.of("h264", width.toLong(), height.toLong(), fps.toLong(), bitrateKbps)
    }
}

/** A message from the phone, read on the computer (`FromPhone`). */
sealed interface FromPhone {
    /** Part of a frame. */
    data object Nothing : FromPhone

    /** A start message; [request] holds its parameters as sent. */
    data class Start(val request: StartRequest) : FromPhone

    /** A whole frame has been put back together. Its toString shows the size only. */
    class FrameArrived(val frame: Frame) : FromPhone {
        override fun toString(): String = "FrameArrived(${frame.size} bytes)"
    }

    /** The phone sent stop with this code. */
    data class Stop(val code: StopCode) : FromPhone

    /** Not this protocol; [error] says what was wrong. */
    data class Broken(val error: CameraWireError) : FromPhone
}

/** A message from the computer, read on the phone (`FromComputer`). */
sealed interface FromComputer {
    /** The computer sent started. */
    data object Started : FromComputer

    /** The computer sent stop with this code. */
    data class Stop(val code: StopCode) : FromComputer

    /** Not this protocol; [error] says what was wrong. */
    data class Broken(val error: CameraWireError) : FromComputer
}

/** The computer's end of one `camera` channel (`CameraReader`): puts frames back together. */
class CameraReader(private val maxFrameBytes: Int) {
    private var expected = 0
    private var started = false
    private var partial: java.io.ByteArrayOutputStream? = null

    /** Reads one message; [FromPhone.Broken] means close the channel, and drops a half frame. */
    fun read(m: ByteArray): FromPhone {
        val r = readInner(m)
        if (r is FromPhone.Broken) partial = null
        return r
    }

    /** The channel or the session is gone: drops a half frame and waits for a new start. */
    fun reset() {
        started = false
        partial = null
    }

    private fun readInner(m: ByteArray): FromPhone {
        if (m.isEmpty()) return FromPhone.Broken(CameraWireError.EMPTY)
        if (m.size > CameraWire.MAX_MESSAGE_BYTES) return FromPhone.Broken(CameraWireError.TOO_LARGE)
        val kind = m[0].toInt() and 0xFF
        if (kind != CameraWire.DATA && partial != null) return FromPhone.Broken(CameraWireError.INSIDE_FRAME)
        fun u(i: Int) = m[i].toInt() and 0xFF
        return when (kind) {
            CameraWire.START -> {
                if (m.size != 12) return FromPhone.Broken(CameraWireError.BAD_LENGTH)
                if (u(1) != CameraWire.VERSION) return FromPhone.Broken(CameraWireError.BAD_VERSION)
                started = true
                val bitrate = (u(8).toLong() shl 24) or (u(9).toLong() shl 16) or (u(10).toLong() shl 8) or u(11).toLong()
                FromPhone.Start(StartRequest(u(2), (u(3) shl 8) or u(4), (u(5) shl 8) or u(6), u(7), bitrate))
            }
            CameraWire.STOP -> if (m.size == 2) FromPhone.Stop(StopCode.fromByte(m[1])) else FromPhone.Broken(CameraWireError.BAD_LENGTH)
            CameraWire.FRAME -> {
                if (!started) return FromPhone.Broken(CameraWireError.FRAME_BEFORE_START)
                if (m.size != 5) return FromPhone.Broken(CameraWireError.BAD_LENGTH)
                val len = (u(1).toLong() shl 24) or (u(2).toLong() shl 16) or (u(3).toLong() shl 8) or u(4).toLong()
                if (len == 0L || len > maxFrameBytes) return FromPhone.Broken(CameraWireError.BAD_FRAME_LENGTH)
                expected = len.toInt()
                // Grown as bytes arrive: a length alone reserves nothing.
                partial = java.io.ByteArrayOutputStream()
                FromPhone.Nothing
            }
            CameraWire.DATA -> {
                val p = partial ?: return FromPhone.Broken(CameraWireError.DATA_WITHOUT_FRAME)
                if (m.size == 1) return FromPhone.Broken(CameraWireError.BAD_LENGTH)
                if (p.size() + m.size - 1 > expected) return FromPhone.Broken(CameraWireError.OVERRUN)
                p.write(m, 1, m.size - 1)
                if (p.size() < expected) return FromPhone.Nothing
                partial = null
                FromPhone.FrameArrived(Frame(p.toByteArray()))
            }
            CameraWire.STARTED -> FromPhone.Broken(CameraWireError.WRONG_SIDE)
            else -> FromPhone.Broken(CameraWireError.UNKNOWN_KIND)
        }
    }

    override fun toString(): String = "CameraReader(arriving=${partial != null})"
}
