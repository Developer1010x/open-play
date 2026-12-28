package org.openplay.core.camera

/**
 * The stream parameters a phone announces for Camera Link. A port of
 * `crates/abilities/openplay-abilities/src/camera_link/params.rs`;
 * `fixtures/camera/params.json` pins both. The computer treats them as
 * untrusted: checked, never fixed up. The phone checks its own choice with the
 * same rules before asking, so it never announces a stream the computer refuses.
 *
 * They travel in the `camera` channel's start message ([CameraWire.start]).
 */
object CameraLimits {
    const val MIN_WIDTH: Int = 160
    const val MAX_WIDTH: Int = 3840
    const val MIN_HEIGHT: Int = 120
    const val MAX_HEIGHT: Int = 2160
    const val MIN_FPS: Int = 1
    const val MAX_FPS: Int = 60
    const val MIN_BITRATE_KBPS: Int = 100
    const val MAX_BITRATE_KBPS: Int = 50_000
}

/** The only codec. Anything else is refused, not converted. */
enum class Codec {
    H264,
    ;

    companion object {
        /** `"h264"` in any ASCII case, as Rust's `eq_ignore_ascii_case`. Nothing else. */
        fun parse(s: String): Codec? {
            if (s.length != 4) return null
            val lower = CharArray(4) { i -> s[i].let { c -> if (c in 'A'..'Z') c + 32 else c } }
            return if (String(lower) == "h264") H264 else null
        }
    }
}

/** Why a set of parameters was refused. [message] is Rust's `Display` text. */
enum class ParamError(val rustName: String, val message: String) {
    CODEC("codec", "only H.264 is accepted"),
    WIDTH("width", "the width is outside ${CameraLimits.MIN_WIDTH}..=${CameraLimits.MAX_WIDTH}"),
    HEIGHT("height", "the height is outside ${CameraLimits.MIN_HEIGHT}..=${CameraLimits.MAX_HEIGHT}"),
    ODD("odd", "the width and height must be even numbers"),
    FPS("fps", "the frame rate is outside ${CameraLimits.MIN_FPS}..=${CameraLimits.MAX_FPS}"),
    BITRATE(
        "bitrate",
        "the bit rate is outside ${CameraLimits.MIN_BITRATE_KBPS}..=${CameraLimits.MAX_BITRATE_KBPS} kbit/s",
    ),
}

/** Thrown when stream parameters break a rule; [error] is the rule. */
class ParamException(val error: ParamError) : IllegalArgumentException(error.message)

/** A checked set of stream parameters. Only [of] makes one. */
@ConsistentCopyVisibility
data class StreamParams private constructor(
    val codec: Codec,
    val width: Int,
    val height: Int,
    val fps: Int,
    val bitrateKbps: Int,
) {
    companion object {
        /**
         * Checks in Rust's order: codec, width, height, odd size, frame rate, bit
         * rate. The numbers are [Long] so every Rust `u32` can be given; a
         * negative one is refused as out of range.
         *
         * @throws ParamException with the first rule broken.
         */
        fun of(codec: String, width: Long, height: Long, fps: Long, bitrateKbps: Long): StreamParams {
            check(codec, width, height, fps, bitrateKbps)?.let { throw ParamException(it) }
            return StreamParams(Codec.H264, width.toInt(), height.toInt(), fps.toInt(), bitrateKbps.toInt())
        }

        /** The first rule broken, or null when [of] would accept these. */
        fun check(codec: String, width: Long, height: Long, fps: Long, bitrateKbps: Long): ParamError? {
            Codec.parse(codec) ?: return ParamError.CODEC
            if (width !in CameraLimits.MIN_WIDTH..CameraLimits.MAX_WIDTH) return ParamError.WIDTH
            if (height !in CameraLimits.MIN_HEIGHT..CameraLimits.MAX_HEIGHT) return ParamError.HEIGHT
            // 4:2:0 H.264 cannot carry an odd size.
            if ((width or height) and 1L != 0L) return ParamError.ODD
            if (fps !in CameraLimits.MIN_FPS..CameraLimits.MAX_FPS) return ParamError.FPS
            if (bitrateKbps !in CameraLimits.MIN_BITRATE_KBPS..CameraLimits.MAX_BITRATE_KBPS) return ParamError.BITRATE
            return null
        }
    }
}
