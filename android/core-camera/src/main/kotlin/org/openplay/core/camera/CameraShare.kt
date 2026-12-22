package org.openplay.core.camera

/**
 * The phone's camera, as CameraX or Camera2 with a MediaCodec H.264 encoder
 * gives it. The app implements this; nothing here touches Android.
 *
 * [open] starts the camera and the encoder at the given parameters; encoded
 * access units then go to [CameraShare.onEncodedFrame]. [close] stops both and
 * must be safe to call when not open.
 */
interface CameraCapture {
    val isOpen: Boolean

    /** False when the camera or the encoder could not be started. */
    fun open(params: StreamParams): Boolean

    fun close()
}

/** What [CameraShare.onEncodedFrame] did with a frame. Nothing is sent unless [QUEUED]. */
enum class ShareFrameResult {
    /** In the send queue (perhaps pushing the oldest out). */
    QUEUED,

    /** Not streaming: the frame is dropped. */
    NOT_STREAMING,

    /** Empty: the computer refuses it, so it is not sent. */
    EMPTY,

    /** Larger than the computer accepts, so it is not sent. */
    TOO_LARGE,

    /** More than the computer accepts in this second, so it is not sent. Never ends the share. */
    TOO_FAST,

    /** That frame was one bad frame too many in a row: the share ended ([StopReason.MISBEHAVING]). */
    ENDED,
}

/**
 * Camera Link on the phone (issue #191): the phone as the computer's webcam.
 *
 * The rules are the computer's (`camera_link/`, ported in [StreamParams],
 * [Watchdog], [FrameQueue] and [CameraLink]); this class makes the phone keep
 * them, so the computer never has to refuse what the phone sends:
 *
 * - The camera is opened only after the computer's person pressed Allow
 *   ([onAnswer] with true) and the app calls [start]. Before that no frame is
 *   captured or sent. There is no timeout that turns into a yes.
 * - One share at a time. [request] while one is asked, allowed or streaming is
 *   refused, never replaces it.
 * - The parameters are checked with the computer's rules before they are
 *   announced ([StreamParams] cannot hold a refused set).
 * - Every encoded frame goes through the computer's own [Watchdog] with the
 *   same [WatchdogConfig] before it is queued: empty and oversized frames are
 *   dropped here and counted, and a run of them ends the share
 *   ([StopReason.MISBEHAVING]) as it would on the computer.
 * - Frames over the rate are dropped first, by a pacer that keeps the
 *   watchdog's own window (`2 * fps` frames in a fixed one-second window,
 *   counting only frames of an acceptable size), so the watchdog never sees a
 *   too-fast frame. An encoder that runs fast only loses frames
 *   ([droppedTooFast]); it does not end the share, because nothing too fast is
 *   ever sent for the computer to count against it.
 * - The send queue is the computer's: [QUEUE_FRAMES] frames, the oldest dropped
 *   when the network is slower than the camera ([FrameQueue.counters]).
 * - No accepted frame for the stall limit ends the share ([StopReason.STALLED]),
 *   because the computer ends it then too.
 * - Every way out closes the camera and drops queued frames: Stop on the phone
 *   ([stop]), Stop on the computer ([onRemoteStop]), the grant revoked
 *   ([onRevoked]), the session gone ([onSessionEnded]), the camera failing
 *   ([onCaptureFailed]).
 * - [isCameraOn] is true whenever the share streams **or** the camera is open,
 *   so a bug in the state cannot hide a live camera. The app must show it.
 *
 * The rate check runs on the phone's clock and the computer's on its own, so
 * network jitter can still bunch frames; the encoder should run at the
 * announced rate, which leaves the computer's 2x margin for that.
 *
 * The request, the answer, Stop and the frames travel on the `camera` data
 * channel: [CameraWire] holds the messages and [CameraChannel] drives this
 * class over the channel.
 * Frames and names are never logged; [toString] shows state and counters only.
 * Not thread-safe: call it from one thread.
 */
class CameraShare(
    private val capture: CameraCapture,
    private val cfg: WatchdogConfig = WatchdogConfig(),
) {
    var state: CameraState = CameraState.Idle
        private set

    /** The parameters announced for the current share, or null. */
    var params: StreamParams? = null
        private set

    var queue: FrameQueue = FrameQueue(QUEUE_FRAMES)
        private set
    var watchdog: Watchdog? = null
        private set
    private var pacer: Pacer? = null

    /** Frames dropped because the camera ran faster than the computer accepts. */
    var droppedTooFast: Long = 0
        private set

    /** The watchdog's rate window, kept in front of it (queue.rs, `judge`). */
    private class Pacer(fps: Int, now: Long) {
        private val maxPerWindow = fps * 2
        private var windowStart = now
        private var inWindow = 0

        /** Whether a frame of an acceptable size at [now] still fits in the window. */
        fun take(now: Long): Boolean {
            if (since(now, windowStart) >= 1_000) {
                windowStart = now
                inWindow = 0
            }
            if (inWindow >= maxPerWindow) return false
            inWindow += 1
            return true
        }
    }

    private val isActive: Boolean
        get() = state == CameraState.Asked || state == CameraState.Allowed || state == CameraState.Streaming

    /** Whether the phone must show that its camera is on. */
    val isCameraOn: Boolean get() = state == CameraState.Streaming || capture.isOpen

    /**
     * The person on the phone chose to share the camera with these parameters.
     * Returns false, changing nothing, while a share is already under way. On
     * true the app announces [params] and waits for the computer's answer.
     */
    fun request(params: StreamParams): Boolean {
        if (isActive) return false
        this.params = params
        queue = FrameQueue(QUEUE_FRAMES)
        watchdog = null
        pacer = null
        droppedTooFast = 0
        state = CameraState.Asked
        return true
    }

    /** The computer's answer. Only counts while asked; returns whether it did. */
    fun onAnswer(allowed: Boolean): Boolean {
        if (state != CameraState.Asked) return false
        if (allowed) state = CameraState.Allowed else finish(StopReason.DENIED)
        return true
    }

    /** Open the camera. Only after an Allow. A camera that will not open ends the share. */
    fun start(now: Long): Boolean {
        val p = params
        if (state != CameraState.Allowed || p == null) return false
        if (!capture.open(p)) {
            finish(StopReason.DEVICE_FAILED)
            return false
        }
        watchdog = Watchdog(cfg, p, now)
        pacer = Pacer(p.fps, now)
        state = CameraState.Streaming
        return true
    }

    /** An encoded access unit from the camera, at [now]. */
    fun onEncodedFrame(frame: Frame, now: Long): ShareFrameResult {
        val dog = watchdog
        val pace = pacer
        if (state != CameraState.Streaming || dog == null || pace == null) return ShareFrameResult.NOT_STREAMING
        if (frame.size in 1..cfg.maxFrameBytes && !pace.take(now)) {
            droppedTooFast += 1
            return ShareFrameResult.TOO_FAST
        }
        val refused = dog.admit(frame.size, now) ?: run {
            queue.push(frame)
            return ShareFrameResult.QUEUED
        }
        if (dog.isMisbehaving) {
            finish(StopReason.MISBEHAVING)
            return ShareFrameResult.ENDED
        }
        return when (refused) {
            FrameRefused.EMPTY -> ShareFrameResult.EMPTY
            FrameRefused.TOO_LARGE -> ShareFrameResult.TOO_LARGE
            FrameRefused.TOO_FAST -> ShareFrameResult.TOO_FAST
        }
    }

    /** The next frame to send, oldest first, or null. Nothing comes out unless streaming. */
    fun nextFrame(): Frame? = if (state == CameraState.Streaming) queue.pop() else null

    /** Call on a timer. Ends a share whose camera has gone quiet. Returns whether it did. */
    fun tick(now: Long): Boolean {
        if (state == CameraState.Streaming && watchdog?.isStalled(now) == true) {
            finish(StopReason.STALLED)
            return true
        }
        return false
    }

    /** Stop, pressed on the phone. The app tells the computer. */
    fun stop(): Boolean = endWith(StopReason.STOPPED)

    /** Stop, pressed on the computer. */
    fun onRemoteStop(): Boolean = endWith(StopReason.STOPPED)

    /** The computer took the Camera grant away. */
    fun onRevoked(): Boolean = endWith(StopReason.REVOKED)

    /** The session with the computer ended, or the phone lost it. */
    fun onSessionEnded(): Boolean = endWith(StopReason.SESSION_ENDED)

    /** The camera or the encoder failed while streaming. */
    fun onCaptureFailed(): Boolean = endWith(StopReason.DEVICE_FAILED)

    private fun endWith(why: StopReason): Boolean {
        val active = isActive
        if (active) finish(why)
        // Closing a camera that is open by mistake is always right.
        if (!active) capture.close()
        return active
    }

    private fun finish(why: StopReason) {
        capture.close()
        queue.clear()
        watchdog = null
        pacer = null
        params = null
        state = CameraState.Stopped(why)
    }

    override fun toString(): String = "CameraShare(state=$state, queue=${queue.counters}, droppedTooFast=$droppedTooFast)"
}
