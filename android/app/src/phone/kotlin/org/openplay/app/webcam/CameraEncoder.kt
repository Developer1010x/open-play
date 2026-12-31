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
import android.os.Bundle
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
 * [use] changes the camera, also while streaming: the encoder and its size stay,
 * and only one camera is ever open.
 *
 * Logs carry steps and sizes, never picture content.
 */
class CameraEncoder(
    context: Context,
    cameraId: String,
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
    private var fps = 0

    @Volatile
    private var config: ByteArray? = null

    /**
     * openCamera was called and its callback has not come yet. The thread is
     * kept until it comes, so a device that opens after [close] is still
     * closed (a quit looper would drop the callback and leave it open).
     */
    private var opening = false

    /** The camera the person picked. */
    @Volatile
    private var wanted = cameraId

    override val isOpen: Boolean get() = open

    override fun open(params: StreamParams): Boolean {
        if (open) return false
        if (app.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            log("camera: no permission")
            return false
        }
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
        fps = params.fps
        open = true
        codec.setCallback(EncoderCallback(), h)
        val input = codec.createInputSurface()
        surface = input
        codec.start()
        opening = true
        h.post { openDevice(input, params.fps) }
        log("camera: opening, ${params.width}x${params.height} at ${params.fps} fps")
        return true
    }

    /** Streams from the camera [cameraId] from now on. Safe at any time, from any thread. */
    fun use(cameraId: String) {
        if (cameraId == wanted) return
        wanted = cameraId
        handler?.post {
            // One still opening is looked at again when it has opened.
            val now = device
            val target = surface
            if (!open || opening || now == null || target == null) return@post
            device = null
            session = null
            now.close()
            opening = true
            openDevice(target, fps)
        }
    }

    /** On the camera thread, with [opening] set. */
    private fun openDevice(target: Surface, fps: Int) {
        if (!open) {
            opening = false
            thread?.quitSafely()
            return
        }
        // Checked in open() too, but this runs later and on another thread.
        if (app.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            opening = false
            failed("camera (no permission)")
            return
        }
        val id = wanted
        log("camera: opening number $id")
        try {
            manager.openCamera(id, DeviceCallback(target, fps), handler)
        } catch (e: Exception) {
            opening = false
            failed("camera (${e.javaClass.simpleName})")
        }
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
            if (camera.id != wanted) {
                // Another was picked while this one opened.
                camera.close()
                opening = true
                openDevice(target, fps)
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
            if (!open || camera !== device) return s.close()
            session = s
            try {
                val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                    addTarget(target)
                    fpsRange(camera.id, fps)?.let { set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, it) }
                }
                s.setRepeatingRequest(request.build(), null, handler)
                // After a change of camera the next picture should stand alone.
                codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
                log("camera: streaming, ${fpsRange(camera.id, fps)} fps")
            } catch (e: Exception) {
                failed("repeating request")
            }
        }

        override fun onConfigureFailed(s: CameraCaptureSession) {
            // Closing a camera to change it also ends up here.
            if (camera === device) failed("session configuration")
        }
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
        /**
         * The cameras this phone has, in its own order. All of them, and not one
         * for each side: some devices call their front camera a back one, and it
         * must still be possible to pick it.
         */
        fun cameras(context: Context): List<PhoneCamera> = try {
            val manager = context.getSystemService(CameraManager::class.java)
            name(manager.cameraIdList.map { it to manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) })
        } catch (e: Exception) {
            emptyList()
        }

        /** Pure, for tests: "Front" and "Back", numbered when there are several of a kind. */
        fun name(cameras: List<Pair<String, Int?>>): List<PhoneCamera> {
            fun side(facing: Int?) = when (facing) {
                CameraCharacteristics.LENS_FACING_FRONT -> "Front"
                CameraCharacteristics.LENS_FACING_BACK -> "Back"
                else -> "Camera"
            }
            val sides = cameras.map { side(it.second) }
            return cameras.mapIndexed { i, (id, _) ->
                val several = sides.count { it == sides[i] } > 1
                PhoneCamera(id, if (several) "${sides[i]} ${sides.take(i + 1).count { it == sides[i] }}" else sides[i])
            }
        }

        /**
         * The size closest to [wantW] x [wantH] that every one of the phone's
         * cameras gives an encoder, so that they can be changed while streaming,
         * held to what the computer accepts ([CameraLimits]). Null if there is none.
         */
        fun pickSize(context: Context, wantW: Int, wantH: Int): Size? {
            val manager = context.getSystemService(CameraManager::class.java)
            val each = cameras(context).mapNotNull { camera ->
                try {
                    manager.getCameraCharacteristics(camera.id).get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                        ?.getOutputSizes(MediaCodec::class.java)?.map { it.width to it.height }
                } catch (e: Exception) {
                    null
                }
            }
            return choose(common(each), wantW, wantH)?.let { Size(it.first, it.second) }
        }

        /** Pure, for tests: the sizes in every list. */
        fun common(each: List<List<Pair<Int, Int>>>): List<Pair<Int, Int>> =
            each.reduceOrNull { a, b -> a.filter { it in b } } ?: emptyList()

        /** Pure, for tests: even sizes within the computer's limits, nearest in area to the wanted one. */
        fun choose(sizes: List<Pair<Int, Int>>, wantW: Int, wantH: Int): Pair<Int, Int>? =
            sizes.filter { (w, h) ->
                w % 2 == 0 && h % 2 == 0 &&
                    w in CameraLimits.MIN_WIDTH..CameraLimits.MAX_WIDTH && h in CameraLimits.MIN_HEIGHT..CameraLimits.MAX_HEIGHT
            }.minByOrNull { (w, h) -> kotlin.math.abs(w.toLong() * h - wantW.toLong() * wantH) }
    }
}

/** One of the phone's cameras: Android's id for it and what the page calls it. */
data class PhoneCamera(val id: String, val label: String)
