package org.openplay.app.webcam

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Range
import android.util.Size
import android.view.Surface
import org.openplay.core.camera.CameraCapture
import org.openplay.core.camera.CameraLimits
import org.openplay.core.camera.StreamParams

/**
 * Camera Link's capture (#191), phone build only: Camera2 straight into the
 * platform's MediaCodec H.264 encoder through its input surface, so no frame
 * passes through app memory before it is encoded.
 *
 * The encoder is set to Constrained Baseline (no B-frames, so access units come
 * out in order) where the platform knows that profile, else Baseline, with a
 * key frame every second. Output is Annex B as MediaCodec writes it; the SPS
 * and PPS (the codec's config buffer) are put in front of every key frame, so
 * the computer's decoder (`byte-stream`, `alignment=au`) can start at any key
 * frame. Each access unit goes to [onFrame].
 *
 * [open] returns at once: the camera opens on a thread of its own and a later
 * failure is reported to [onFailed]. [close] stops the camera and the encoder,
 * and is safe to call at any time. Requires the CAMERA permission, which the
 * page asks for only when the person starts the webcam.
 *
 * Logs carry steps and sizes, never picture content.
 */
class CameraEncoder(
    context: Context,
    private val onFrame: (ByteArray) -> Unit,
    private val onFailed: () -> Unit,
    private val log: (String) -> Unit,
) : CameraCapture {
    private val app = context.applicationContext
    private val manager = app.getSystemService(CameraManager::class.java)

    @Volatile
    private var open = false
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var codec: MediaCodec? = null
    private var surface: Surface? = null

    @Volatile
    private var config: ByteArray? = null

    /**
     * openCamera was called and its callback has not come yet. The thread is
     * kept until it comes, so a device that opens after [close] is still
     * closed (a quit looper would drop the callback and leave it open).
     */
    private var opening = false

    override val isOpen: Boolean get() = open

    override fun open(params: StreamParams): Boolean {
        if (open) return false
        if (app.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            log("camera: no permission")
            return false
        }
        val id = pickCamera(manager) ?: return false.also { log("camera: none on this phone") }
        val codec = try {
            startEncoder(params)
        } catch (e: Exception) {
            log("camera: encoder did not start (${e.javaClass.simpleName})")
            return false
        }
        val t = HandlerThread("openplay-camera").apply { start() }
        val h = Handler(t.looper)
        thread = t
        handler = h
        this.codec = codec
        open = true
        codec.setCallback(EncoderCallback(), h)
        val input = codec.createInputSurface()
        surface = input
        codec.start()
        try {
            opening = true
            manager.openCamera(id, DeviceCallback(input, params.fps), h)
        } catch (e: Exception) {
            log("camera: did not open (${e.javaClass.simpleName})")
            opening = false
            close()
            return false
        }
        log("camera: opening, ${params.width}x${params.height} at ${params.fps} fps")
        return true
    }

    private fun startEncoder(p: StreamParams): MediaCodec {
        val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        val profiles = buildList {
            if (Build.VERSION.SDK_INT >= 27) add(MediaCodecInfo.CodecProfileLevel.AVCProfileConstrainedBaseline)
            add(MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
        }
        var last: Exception? = null
        for (profile in profiles) {
            try {
                codec.configure(format(p, profile), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                return codec
            } catch (e: Exception) {
                last = e
                codec.reset()
            }
        }
        codec.release()
        throw last ?: IllegalStateException("no profile")
    }

    private fun format(p: StreamParams, profile: Int) =
        MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, p.width, p.height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, p.bitrateKbps * 1000)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_VBR)
            setInteger(MediaFormat.KEY_FRAME_RATE, p.fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            setInteger(MediaFormat.KEY_PROFILE, profile)
            setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel31)
        }

    override fun close() {
        if (!open) return
        open = false
        val h = handler
        val stop = Runnable {
            try {
                session?.close()
            } catch (_: Exception) {
            }
            try {
                device?.close()
            } catch (_: Exception) {
            }
            try {
                codec?.stop()
            } catch (_: Exception) {
            }
            codec?.release()
            surface?.release()
            session = null
            device = null
            codec = null
            surface = null
            config = null
            if (!opening) thread?.quitSafely()
        }
        if (h == null || !h.post(stop)) stop.run()
        log("camera: closed")
    }

    private fun failed(step: String) {
        if (!open) return
        log("camera: $step failed")
        close()
        onFailed()
    }

    private inner class DeviceCallback(private val target: Surface, private val fps: Int) : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            opening = false
            if (!open) {
                camera.close()
                thread?.quitSafely()
                return
            }
            device = camera
            try {
                @Suppress("DEPRECATION") // The SessionConfiguration form needs API 28; minSdk is 26.
                camera.createCaptureSession(listOf(target), SessionCallback(camera, target, fps), handler)
            } catch (e: Exception) {
                failed("capture session")
            }
        }

        override fun onDisconnected(camera: CameraDevice) {
            opening = false
            camera.close()
            if (!open) thread?.quitSafely()
            failed("camera (disconnected)")
        }

        override fun onError(camera: CameraDevice, error: Int) {
            opening = false
            camera.close()
            if (!open) thread?.quitSafely()
            failed("camera (error $error)")
        }
    }

    private inner class SessionCallback(
        private val camera: CameraDevice,
        private val target: Surface,
        private val fps: Int,
    ) : CameraCaptureSession.StateCallback() {
        override fun onConfigured(s: CameraCaptureSession) {
            if (!open) return s.close()
            session = s
            try {
                val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                    addTarget(target)
                    fpsRange(camera.id, fps)?.let { set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, it) }
                }
                s.setRepeatingRequest(request.build(), null, handler)
                log("camera: streaming")
            } catch (e: Exception) {
                failed("repeating request")
            }
        }

        override fun onConfigureFailed(s: CameraCaptureSession) = failed("session configuration")
    }

    /** The camera's frame-rate range closest to [fps] that includes it, if any. */
    private fun fpsRange(id: String, fps: Int): Range<Int>? =
        manager.getCameraCharacteristics(id).get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            ?.filter { fps in it.lower..it.upper }
            ?.minByOrNull { it.upper - it.lower }

    private inner class EncoderCallback : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {}

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (!open) return
            try {
                val buffer = codec.getOutputBuffer(index)
                if (buffer != null && info.size > 0) {
                    buffer.position(info.offset)
                    buffer.limit(info.offset + info.size)
                    val bytes = ByteArray(info.size)
                    buffer.get(bytes)
                    when {
                        info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0 -> config = bytes
                        info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0 -> onFrame(config?.plus(bytes) ?: bytes)
                        else -> onFrame(bytes)
                    }
                }
                codec.releaseOutputBuffer(index, false)
            } catch (e: IllegalStateException) {
                failed("encoder output")
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) = failed("encoder")

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {}
    }

    companion object {
        /** The back camera, else the first one. */
        fun pickCamera(manager: CameraManager): String? = try {
            val ids = manager.cameraIdList
            ids.firstOrNull {
                manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
            } ?: ids.firstOrNull()
        } catch (e: Exception) {
            null
        }

        /**
         * The camera's size for an encoder that is closest to [wantW] x [wantH],
         * held to what the computer accepts ([CameraLimits]), or null with no camera.
         */
        fun pickSize(context: Context, wantW: Int, wantH: Int): Size? {
            val manager = context.getSystemService(CameraManager::class.java)
            val id = pickCamera(manager) ?: return null
            val sizes = try {
                manager.getCameraCharacteristics(id).get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                    ?.getOutputSizes(MediaCodec::class.java)
            } catch (e: Exception) {
                null
            } ?: return null
            return choose(sizes.map { it.width to it.height }, wantW, wantH)?.let { Size(it.first, it.second) }
        }

        /** Pure, for tests: even sizes within the computer's limits, nearest in area to the wanted one. */
        fun choose(sizes: List<Pair<Int, Int>>, wantW: Int, wantH: Int): Pair<Int, Int>? =
            sizes.filter { (w, h) ->
                w % 2 == 0 && h % 2 == 0 &&
                    w in CameraLimits.MIN_WIDTH..CameraLimits.MAX_WIDTH && h in CameraLimits.MIN_HEIGHT..CameraLimits.MAX_HEIGHT
            }.minByOrNull { (w, h) -> kotlin.math.abs(w.toLong() * h - wantW.toLong() * wantH) }
    }
}
