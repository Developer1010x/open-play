package org.openplay.app.share

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Bundle
import android.os.SystemClock
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentLinkedQueue
import org.webrtc.EncodedImage
import org.webrtc.VideoCodecStatus
import org.webrtc.VideoEncoder
import org.webrtc.VideoFrame
import org.webrtc.YuvHelper

/**
 * A libwebrtc [VideoEncoder] over the platform's own `MediaCodec` H.264 encoder,
 * fed YUV in byte buffers: the path for encoders libwebrtc's hardware factory
 * does not list, such as the emulator's software `c2.android.avc.encoder`.
 *
 * - Input: each frame is converted to I420 (`toI420`, on the GPU for a screen
 *   texture) and copied by libyuv into the codec's buffer in the layout the
 *   codec said it takes: planar I420 (`COLOR_FormatYUV420Planar`) or
 *   semi-planar NV12 (`COLOR_FormatYUV420SemiPlanar`), tightly packed.
 * - Rate: the start bitrate goes into the format, and every change libwebrtc's
 *   congestion control asks for ([setRates]) is passed on with
 *   `PARAMETER_KEY_VIDEO_BITRATE`, at most once a second and only when it moved
 *   by a tenth or more (encoders stall when this is set every frame).
 * - Key frames: when libwebrtc asks (a receiver's PLI), with
 *   `PARAMETER_KEY_REQUEST_SYNC_FRAME`, and every [KEY_FRAME_SECONDS] seconds.
 * - Output: Annex B as the codec writes it; the SPS and PPS (the codec's config
 *   buffer) are put in front of every key frame, so a receiver that joins or
 *   loses packets can always decode the next key frame.
 *
 * Calls from libwebrtc come on its encoder thread; output is drained on a
 * thread of its own. Logs carry sizes and states, never picture content.
 */
class MediaCodecH264Encoder(private val choice: EncoderChoice, private val log: (String) -> Unit) : VideoEncoder {
    private var codec: MediaCodec? = null
    private var callback: VideoEncoder.Callback? = null
    private var width = 0
    private var height = 0
    private var fps = 30
    private var bitrateBps = 0
    private var appliedBitrateBps = 0
    private var lastRateChange = 0L

    @Volatile
    private var running = false
    private var drain: Thread? = null

    @Volatile
    private var config: ByteArray? = null

    /** Capture times of the frames in the codec, by presentation time, oldest first. */
    private val inFlight = ConcurrentLinkedQueue<Long>()

    override fun initEncode(settings: VideoEncoder.Settings, callback: VideoEncoder.Callback): VideoCodecStatus {
        this.callback = callback
        fps = settings.maxFramerate.coerceIn(1, 60)
        bitrateBps = if (settings.startBitrate > 0) settings.startBitrate * 1000 else DEFAULT_BITRATE_BPS
        return start(settings.width, settings.height)
    }

    private fun format(w: Int, h: Int, baseline: Boolean): MediaFormat =
        MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, choice.colorFormat)
            setInteger(MediaFormat.KEY_BIT_RATE, bitrateBps)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_VBR)
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, KEY_FRAME_SECONDS)
            if (baseline) {
                // Constrained Baseline, as offered: no B-frames, so output order is input order.
                setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
                setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel31)
            }
        }

    private fun start(w: Int, h: Int): VideoCodecStatus {
        if (w <= 0 || h <= 0 || w % 2 != 0 || h % 2 != 0) {
            log("encoder: refused size ${w}x$h (must be even)")
            return VideoCodecStatus.ERR_SIZE
        }
        width = w
        height = h
        return try {
            val c = MediaCodec.createByCodecName(choice.name)
            try {
                c.configure(format(w, h, baseline = true), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            } catch (e: Exception) {
                // Some encoders refuse an explicit profile and level; take their default.
                // (A new format, not removeKey: that needs API 29.)
                log("encoder: profile and level refused (${e.javaClass.simpleName}), using the default")
                try {
                    c.reset()
                    c.configure(format(w, h, baseline = false), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                } catch (again: Exception) {
                    c.release()
                    throw again
                }
            }
            c.start()
            codec = c
            appliedBitrateBps = bitrateBps
            config = null
            inFlight.clear()
            running = true
            drain = Thread({ drainLoop(c) }, "openplay-h264-out").apply { start() }
            log("encoder: ${choice.name} ${w}x$h at $fps fps, ${bitrateBps / 1000} kbit/s, colour ${choice.colorFormat}")
            VideoCodecStatus.OK
        } catch (e: Exception) {
            log("encoder: could not start ${choice.name}: ${e.javaClass.simpleName}")
            stopCodec()
            VideoCodecStatus.FALLBACK_SOFTWARE
        }
    }

    override fun encode(frame: VideoFrame, info: VideoEncoder.EncodeInfo?): VideoCodecStatus {
        if (codec == null) return VideoCodecStatus.UNINITIALIZED
        val w = frame.buffer.width
        val h = frame.buffer.height
        if (w != width || h != height) {
            log("encoder: size changed to ${w}x$h, restarting")
            stopCodec()
            val status = start(w, h)
            if (status != VideoCodecStatus.OK) return status
        }
        val c = codec ?: return VideoCodecStatus.UNINITIALIZED
        val index = try {
            c.dequeueInputBuffer(INPUT_WAIT_US)
        } catch (e: IllegalStateException) {
            log("encoder: input failed: ${e.javaClass.simpleName}")
            return VideoCodecStatus.ERROR
        }
        // No room: drop this frame, as libwebrtc's own encoder does.
        if (index < 0) return VideoCodecStatus.NO_OUTPUT

        if (info?.frameTypes?.any { it == EncodedImage.FrameType.VideoFrameKey } == true) {
            c.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
        }
        applyRate(c)

        val input = c.getInputBuffer(index) ?: return VideoCodecStatus.ERROR
        val i420 = frame.buffer.toI420() ?: return VideoCodecStatus.ERROR
        val size = w * h * 3 / 2
        try {
            if (input.capacity() < size) {
                log("encoder: input buffer too small for ${w}x$h")
                c.queueInputBuffer(index, 0, 0, 0, 0)
                return VideoCodecStatus.ERROR
            }
            input.clear()
            copy(i420, input, w, h)
        } finally {
            i420.release()
        }
        val ptsUs = frame.timestampNs / 1000
        inFlight.add(frame.timestampNs)
        c.queueInputBuffer(index, 0, size, ptsUs, 0)
        return VideoCodecStatus.OK
    }

    /** I420 into [out] as the codec's colour format wants it, tightly packed. */
    private fun copy(src: VideoFrame.I420Buffer, out: ByteBuffer, w: Int, h: Int) {
        val ySize = w * h
        val cSize = ySize / 4
        fun slice(offset: Int, length: Int): ByteBuffer {
            val d = out.duplicate()
            d.position(offset)
            d.limit(offset + length)
            return d.slice()
        }
        when (choice.colorFormat) {
            MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420SemiPlanar ->
                YuvHelper.I420ToNV12(
                    src.dataY, src.strideY, src.dataU, src.strideU, src.dataV, src.strideV,
                    slice(0, ySize), w, slice(ySize, cSize * 2), w, w, h,
                )
            else -> // COLOR_FormatYUV420Planar
                YuvHelper.I420Copy(
                    src.dataY, src.strideY, src.dataU, src.strideU, src.dataV, src.strideV,
                    slice(0, ySize), w, slice(ySize, cSize), w / 2, slice(ySize + cSize, cSize), w / 2, w, h,
                )
        }
    }

    private fun applyRate(c: MediaCodec) {
        val now = SystemClock.elapsedRealtime()
        val target = bitrateBps
        if (target == appliedBitrateBps || now - lastRateChange < 1000) return
        if (kotlin.math.abs(target - appliedBitrateBps) < appliedBitrateBps / 10) return
        c.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, target) })
        appliedBitrateBps = target
        lastRateChange = now
    }

    private fun drainLoop(c: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (running) {
            val index = try {
                c.dequeueOutputBuffer(info, OUTPUT_WAIT_US)
            } catch (e: IllegalStateException) {
                if (running) log("encoder: output failed: ${e.javaClass.simpleName}")
                return
            }
            if (index < 0) continue
            try {
                val out = c.getOutputBuffer(index) ?: continue
                out.position(info.offset)
                out.limit(info.offset + info.size)
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                    config = ByteArray(info.size).also { out.get(it) }
                    continue
                }
                val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                val prefix = if (key) config else null
                val data = ByteBuffer.allocateDirect(info.size + (prefix?.size ?: 0))
                prefix?.let { data.put(it) }
                data.put(out)
                data.rewind()
                val captureNs = inFlight.poll() ?: (info.presentationTimeUs * 1000)
                val image = EncodedImage.builder()
                    .setBuffer(data) {}
                    .setEncodedWidth(width)
                    .setEncodedHeight(height)
                    .setCaptureTimeNs(captureNs)
                    .setFrameType(if (key) EncodedImage.FrameType.VideoFrameKey else EncodedImage.FrameType.VideoFrameDelta)
                    .setRotation(0)
                    .setQp(null)
                    .createEncodedImage()
                callback?.onEncodedFrame(image, VideoEncoder.CodecSpecificInfoH264())
                image.release()
            } finally {
                try {
                    c.releaseOutputBuffer(index, false)
                } catch (_: IllegalStateException) {
                }
            }
        }
    }

    private fun stopCodec() {
        running = false
        drain?.join(1000)
        drain = null
        codec?.let {
            try {
                it.stop()
            } catch (_: Exception) {
            }
            it.release()
        }
        codec = null
    }

    override fun release(): VideoCodecStatus {
        stopCodec()
        callback = null
        return VideoCodecStatus.OK
    }

    override fun setRateAllocation(allocation: VideoEncoder.BitrateAllocation, framerate: Int): VideoCodecStatus {
        val sum = allocation.sum
        if (sum > 0) bitrateBps = sum
        if (framerate > 0) fps = framerate.coerceIn(1, 60)
        return VideoCodecStatus.OK
    }

    override fun getScalingSettings(): VideoEncoder.ScalingSettings = VideoEncoder.ScalingSettings.OFF

    override fun getImplementationName(): String = "OpenPlay MediaCodec ${choice.name}"

    override fun isHardwareEncoder(): Boolean = choice.hardware

    companion object {
        const val KEY_FRAME_SECONDS = 2
        const val DEFAULT_BITRATE_BPS = 2_000_000
        private const val INPUT_WAIT_US = 20_000L
        private const val OUTPUT_WAIT_US = 100_000L

        private val LAYOUTS = listOf(
            MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Planar,
            MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420SemiPlanar,
        )

        /** Every H.264 encoder that takes I420 or NV12 in a byte buffer, hardware first. */
        fun candidates(): List<EncoderChoice> = codecList()
            .filter { it.isEncoder && it.supportedTypes.any { t -> t.equals(MediaFormat.MIMETYPE_VIDEO_AVC, ignoreCase = true) } }
            .mapNotNull { info ->
                val formats = try {
                    info.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC).colorFormats.toSet()
                } catch (_: IllegalArgumentException) {
                    return@mapNotNull null
                }
                val layout = LAYOUTS.firstOrNull { it in formats } ?: return@mapNotNull null
                EncoderChoice(info.name, layout, info.isHardware())
            }
            .sortedByDescending { it.hardware }

        fun pick(): EncoderChoice? = candidates().firstOrNull()
    }
}
