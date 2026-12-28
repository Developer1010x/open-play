package org.openplay.core.captions

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Turns the received audio track into what the recogniser is fed: 16 kHz, mono,
 * `Float` in [-1, 1). Its input is exactly what libwebrtc's
 * `AudioTrackSink.onData(ByteBuffer, int, int, int, int, long)` hands over
 * (16-bit interleaved PCM in the platform's little-endian order, then bits per
 * sample, sample rate, channel count and frame count, per WebRTC's
 * AudioTrackSink.java; the class file carries no parameter names).
 *
 * Channels are averaged. Down to 16 kHz each output sample is the mean of the
 * input samples in its slot (a box filter: crude, but it removes most of what
 * would fold back from above 8 kHz); below 16 kHz the last sample is held. The
 * slots are counted from the start of the stream, so the output does not depend
 * on how the input was cut into calls. Anything malformed is refused, counted,
 * and gives no samples: this runs on WebRTC's audio thread and never throws.
 */
class Downmix {
    private var rate = 0
    private var inIndex = 0L
    private var outIndex = 0L
    private var sum = 0.0
    private var count = 0
    private var last = 0f

    /** Calls refused as malformed. A number only. */
    var refused = 0L
        private set

    /** Converts one buffer of received audio. Malformed input gives an empty array and is counted in [refused]. */
    fun convert(data: ByteBuffer, bitsPerSample: Int, sampleRate: Int, channels: Int, frames: Int): FloatArray {
        val bytes = frames.toLong() * channels * 2
        if (bitsPerSample != 16 || sampleRate !in MIN_RATE..MAX_RATE || channels !in 1..MAX_CHANNELS ||
            frames < 0 || bytes > data.remaining()
        ) {
            refused++
            return FloatArray(0)
        }
        if (sampleRate != rate) {
            rate = sampleRate; inIndex = 0; outIndex = 0; sum = 0.0; count = 0
        }
        val pcm = data.duplicate().order(ByteOrder.LITTLE_ENDIAN)
        val out = FloatArray((frames.toLong() * TARGET_RATE / sampleRate + 2).toInt())
        var n = 0
        for (f in 0 until frames) {
            var mix = 0
            for (c in 0 until channels) mix += pcm.getShort().toInt()
            val s = mix.toFloat() / channels / 32768f
            sum += s; count++; inIndex++
            // Close every output slot that ends at or before this input sample.
            while ((outIndex + 1) * sampleRate <= inIndex * TARGET_RATE) {
                last = if (count > 0) (sum / count).toFloat() else last
                if (n == out.size) return out.copyOf(n) // cannot happen; bounded anyway
                out[n++] = last
                outIndex++; sum = 0.0; count = 0
            }
        }
        return out.copyOf(n)
    }

    internal fun carryRefused(n: Long) {
        refused = n
    }

    override fun toString() = "Downmix(rate: $rate, refused: $refused)"

    companion object {
        const val TARGET_RATE = 16_000
        const val MIN_RATE = 8_000
        const val MAX_RATE = 192_000
        const val MAX_CHANNELS = 8
    }
}

/** 16-bit little-endian PCM of [samples], clamped, for the recogniser's pipe. */
fun toPcm16Le(samples: FloatArray): ByteArray {
    val out = ByteArray(samples.size * 2)
    for ((i, f) in samples.withIndex()) {
        val v = (f * 32768f).toInt().coerceIn(-32768, 32767)
        out[2 * i] = (v and 0xFF).toByte()
        out[2 * i + 1] = (v shr 8 and 0xFF).toByte()
    }
    return out
}
