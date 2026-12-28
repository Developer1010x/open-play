package org.openplay.app.airplay

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import android.view.Surface
import org.openplay.core.airplay.AirPlayNative

/**
 * Decodes the mirrored screen with the device's hardware H.264 decoder,
 * straight onto a [Surface], and shows each frame at the time the Rust
 * receiver gives for it (`playout::ReleaseClock`).
 *
 * The method is that of the open-source AirPlay receiver for Android by jqssun
 * (`android-airplay-server`, GPL-3.0: `VideoRenderer.kt`, `DecoderSelector.kt`,
 * whose decoder options follow moonlight-android's `MediaCodecHelper`): a
 * hardware decoder asked for low latency with the options it knows, falling
 * back option by option; decoding to a surface with no copy of the picture;
 * `releaseOutputBuffer(index, time)` so the display shows the frame on the
 * right refresh. Written for OpenPlay, not copied.
 *
 * One thread owns the codec. Frames are copied once, by Rust, into the codec's
 * own input buffer. Nothing here logs a frame.
 */
class AirPlayDecoder(
    private val handle: Long,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    /** The decoded picture's size (after cropping), on this decoder's thread. */
    private val onPictureSize: (Int, Int) -> Unit,
) {
    @Volatile
    private var surface: Surface? = null

    @Volatile
    private var running = true

    /** The decoder in use, for the stats line. */
    @Volatile
    var decoderName: String = ""
        private set

    private val thread = Thread(::loop, "openplay-airplay-decode").apply { start() }

    /** The surface to draw on, or null when there is none (the codec is released). */
    fun setSurface(s: Surface?) {
        surface = s
    }

    /** Ends the decoding thread and waits up to two seconds for it. */
    fun stop() {
        running = false
        thread.join(2_000)
    }

    private fun loop() {
        var codec: MediaCodec? = null
        var codecSurface: Surface? = null
        var pending = -1
        var fed = 0L
        val meta = LongArray(2)
        val info = MediaCodec.BufferInfo()
        fun release() {
            codec?.let {
                try {
                    it.stop()
                } catch (_: RuntimeException) {
                }
                it.release()
            }
            codec = null
            codecSurface = null
            pending = -1
            fed = 0
        }
        try {
            while (running) {
                val s = surface
                if (s == null || !s.isValid) {
                    if (codec != null) {
                        release()
                        // What waited was for the old codec: start again from a keyframe.
                        AirPlayNative.decoderReset(handle)
                    }
                    Thread.sleep(20)
                    continue
                }
                try {
                    if (codec == null || codecSurface !== s) {
                        release()
                        codec = open(s)
                        codecSurface = s
                    }
                    val c = codec ?: continue
                    // Decoded frames first, and never behind a wait: a frame released
                    // late by this loop is a stutter the network did not cause.
                    drain(c, info, 0)
                    if (pending < 0) pending = c.dequeueInputBuffer(0)
                    if (pending >= 0) {
                        val buffer = c.getInputBuffer(pending) ?: throw IllegalStateException("no input buffer")
                        buffer.clear()
                        val n = AirPlayNative.nextFrame(handle, buffer, meta, 2)
                        if (n > 0) {
                            if (meta[1] == 1L && fed > 0) {
                                // New SPS and PPS (the device turned, or came back): a decoder
                                // that cannot change size mid-stream shows garbage, so give
                                // the frame to a fresh one.
                                val frame = ByteArray(n)
                                buffer.get(frame, 0, n)
                                release()
                                val fresh = open(s)
                                codec = fresh
                                codecSurface = s
                                val index = fresh.dequeueInputBuffer(500_000)
                                if (index < 0) throw IllegalStateException("fresh decoder gave no input buffer")
                                val b = fresh.getInputBuffer(index) ?: throw IllegalStateException("no input buffer")
                                b.clear()
                                b.put(frame)
                                fresh.queueInputBuffer(index, 0, n, meta[0] / 1_000, 0)
                                fed = 1
                                continue
                            }
                            c.queueInputBuffer(pending, 0, n, meta[0] / 1_000, 0)
                            pending = -1
                            fed++
                        }
                    } else {
                        // The decoder has no room: wait on its output, not in a spin.
                        drain(c, info, 2_000)
                    }
                } catch (e: MediaCodec.CodecException) {
                    Log.w(TAG, "decoder error, starting again: ${e.diagnosticInfo}")
                    release()
                    AirPlayNative.decoderReset(handle)
                } catch (e: IllegalStateException) {
                    Log.w(TAG, "decoder state error, starting again")
                    release()
                    AirPlayNative.decoderReset(handle)
                } catch (e: RuntimeException) {
                    val message = e.message.orEmpty()
                    if ("FRAME_TOO_LARGE" in message) {
                        // Rust dropped it and waits for a keyframe; the codec is unharmed.
                        Log.w(TAG, "a frame larger than the decoder's input buffer was dropped")
                    } else if ("UNKNOWN_HANDLE" in message) {
                        return // the receiver was stopped
                    } else {
                        throw e
                    }
                }
            }
        } catch (e: RuntimeException) {
            Log.e(TAG, "decoder thread ended: ${e.javaClass.simpleName}")
        } finally {
            release()
        }
    }

    /** Release every decoded frame; [firstWaitUs] is how long to wait for the first. */
    private fun drain(c: MediaCodec, info: MediaCodec.BufferInfo, firstWaitUs: Long) {
        var wait = firstWaitUs
        while (true) {
            val index = c.dequeueOutputBuffer(info, wait)
            wait = 0
            if (index >= 0) {
                val at = AirPlayNative.releaseAt(handle, info.presentationTimeUs * 1_000, System.nanoTime())
                c.releaseOutputBuffer(index, at)
            } else if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                val f = c.outputFormat
                var w = f.getInteger(MediaFormat.KEY_WIDTH)
                var h = f.getInteger(MediaFormat.KEY_HEIGHT)
                if (f.containsKey("crop-right") && f.containsKey("crop-left")) {
                    w = f.getInteger("crop-right") - f.getInteger("crop-left") + 1
                }
                if (f.containsKey("crop-bottom") && f.containsKey("crop-top")) {
                    h = f.getInteger("crop-bottom") - f.getInteger("crop-top") + 1
                }
                if (w > 0 && h > 0) onPictureSize(w, h)
            } else if (index == MediaCodec.INFO_TRY_AGAIN_LATER) {
                return
            }
        }
    }

    /** A started decoder, with as many low-latency options as it accepts. */
    private fun open(surface: Surface): MediaCodec {
        val chosen = choose()
        var lastError: Exception? = null
        for (level in 0..LEVELS) {
            val codec = if (chosen != null) MediaCodec.createByCodecName(chosen.name) else MediaCodec.createDecoderByType(AVC)
            try {
                codec.configure(format(codec.name, chosen, level), surface, null, 0)
                codec.start()
                decoderName = codec.name
                Log.i(TAG, "decoder ${codec.name}, low-latency level $level, ${width}x$height at $fps")
                return codec
            } catch (e: Exception) {
                codec.release()
                lastError = e
            }
        }
        throw IllegalStateException("no H.264 decoder could be started", lastError)
    }

    /**
     * Level 0 asks for everything; each next level drops the riskiest option
     * left, down to a plain format at [LEVELS].
     */
    private fun format(name: String, info: MediaCodecInfo?, level: Int): MediaFormat {
        val f = MediaFormat.createVideoFormat(AVC, width, height)
        f.setInteger(MediaFormat.KEY_FRAME_RATE, fps)
        // A screen full of text at 1080p can pass the default input size.
        f.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxOf(width * height * 3 / 4, 1024 * 1024))
        val lower = name.lowercase()
        val qualcomm = lower.startsWith("omx.qcom") || lower.startsWith("c2.qti")
        if (level < 1 && Build.VERSION.SDK_INT >= 30 && info != null && lowLatency(info)) {
            f.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        }
        if (level < 2 && Build.VERSION.SDK_INT >= 26) {
            // Vendor switches that stop the decoder holding frames back to reorder them.
            when {
                qualcomm -> {
                    f.setInteger("vendor.qti-ext-dec-picture-order.enable", 1)
                    f.setInteger("vendor.qti-ext-dec-low-latency.enable", 1)
                }
                lower.startsWith("omx.exynos") || lower.startsWith("c2.exynos") ->
                    f.setInteger("vendor.rtc-ext-dec-low-latency.enable", 1)
                lower.startsWith("omx.hisi") || lower.startsWith("c2.hisi") -> {
                    f.setInteger("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req", 1)
                    f.setInteger("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-rdy", -1)
                }
                lower.startsWith("omx.amlogic") || lower.startsWith("c2.amlogic") ->
                    f.setInteger("vendor.low-latency.enable", 1)
            }
        }
        if (level < 3) {
            // Run flat out (Qualcomm), or at real-time priority (the rest).
            if (qualcomm) f.setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE.toInt())
            else f.setInteger(MediaFormat.KEY_PRIORITY, 0)
        }
        return f
    }

    /** A hardware decoder that says it supports low latency, else any hardware one. */
    private fun choose(): MediaCodecInfo? {
        val all = try {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { c ->
                !c.isEncoder && c.supportedTypes.any { it.equals(AVC, ignoreCase = true) } && hardware(c)
            }
        } catch (_: RuntimeException) {
            emptyList()
        }
        return all.firstOrNull { lowLatency(it) } ?: all.firstOrNull()
    }

    private fun hardware(c: MediaCodecInfo): Boolean {
        if (Build.VERSION.SDK_INT >= 29) return c.isHardwareAccelerated && !c.isSoftwareOnly
        val n = c.name.lowercase()
        return !n.startsWith("omx.google.") && !n.startsWith("c2.android.") && (n.startsWith("omx.") || n.startsWith("c2."))
    }

    private fun lowLatency(c: MediaCodecInfo): Boolean = Build.VERSION.SDK_INT >= 30 && try {
        c.getCapabilitiesForType(AVC).isFeatureSupported(CodecCapabilities.FEATURE_LowLatency)
    } catch (_: RuntimeException) {
        false
    }

    companion object {
        private const val TAG = "OpenPlayAirPlay"
        const val AVC = MediaFormat.MIMETYPE_VIDEO_AVC
        private const val LEVELS = 3

        /** Whether some hardware decoder here plays [width] x [height] at [fps]. */
        fun supports(width: Int, height: Int, fps: Int): Boolean = try {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { c ->
                !c.isEncoder && c.supportedTypes.any { it.equals(AVC, ignoreCase = true) } &&
                    c.getCapabilitiesForType(AVC).videoCapabilities?.areSizeAndRateSupported(width, height, fps.toDouble()) == true
            }
        } catch (_: RuntimeException) {
            false
        }
    }
}
