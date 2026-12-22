package org.openplay.core.camera

import org.openplay.core.links.DataChannel
import org.openplay.core.links.Flush
import org.openplay.core.links.Outbox

/**
 * Camera Link's transport on the phone: a [CameraShare] over the `camera`
 * data channel ([CameraWire]).
 *
 * The app opens the channel only after the computer granted Camera and it
 * called [CameraShare.onAnswer] with true, then calls [attach]: that sends
 * **start** with the share's parameters. The camera opens only when the
 * computer answers **started** ([CameraShare.start]); before that no frame is
 * captured or sent. A **stop** from the computer, a message that is not this
 * protocol, or the channel closing ends the share and closes the camera.
 *
 * Frames: the app hands each encoded access unit to [onEncodedFrame], then
 * calls [pump] (and on a timer). A frame is taken from the share's queue only
 * when the previous one has fully gone to the channel, so a slow network
 * drops the oldest frame in the share's queue instead of piling up here.
 *
 * Call everything from one thread. Frames are never logged.
 */
class CameraChannel(
    private val channel: DataChannel,
    private val share: CameraShare,
    /** Milliseconds on the clock the share's watchdog uses. */
    private val clock: () -> Long,
    private val maxFrameBytes: Int = WatchdogConfig().maxFrameBytes,
    /** The share ended; the code is the computer's, or null when it ended here or the channel broke. */
    private val onEnded: (StopCode?) -> Unit = {},
) {
    private val outbox = Outbox()

    var ended: Boolean = false
        private set

    /** Registers on the channel and announces the parameters. False if the share is not allowed yet. */
    fun attach(): Boolean {
        val p = share.params
        if (share.state != CameraState.Allowed || p == null) return false
        channel.setOnMessage { onMessage(it) }
        send(listOf(CameraWire.start(p)))
        return true
    }

    /** One message from the computer. */
    fun onMessage(message: ByteArray) {
        if (ended) return
        val now = clock()
        when (val m = CameraWire.readFromComputer(message)) {
            FromComputer.Started -> if (!share.start(now)) {
                // The camera failed to open, or this is a second started: either
                // way the share is over, and the camera must not stay open.
                share.onSessionEnded()
                end(StopCode.DEVICE_FAILED, fromComputer = null)
            }
            is FromComputer.Stop -> {
                share.onRemoteStop()
                end(null, fromComputer = m.code)
            }
            is FromComputer.Broken -> {
                share.onSessionEnded()
                end(null, fromComputer = null)
            }
        }
    }

    /** An encoded access unit from the camera. */
    fun onEncodedFrame(frame: Frame): ShareFrameResult {
        val r = share.onEncodedFrame(frame, clock())
        if (r == ShareFrameResult.ENDED) end(StopCode.MISBEHAVING, fromComputer = null)
        return r
    }

    /** Sends what can go now. Call after each frame and on a timer. */
    fun pump() {
        if (ended) return
        if (share.tick(clock())) {
            end(StopCode.STALLED, fromComputer = null)
            return
        }
        while (!ended && outbox.isEmpty) {
            val frame = share.nextFrame() ?: return
            send(CameraWire.frame(frame, maxFrameBytes))
        }
        if (!ended) flush()
    }

    /** Stop pressed on the phone: tells the computer, closes the camera and the channel. */
    fun stop() {
        if (ended) return
        share.stop()
        end(StopCode.STOPPED, fromComputer = null)
    }

    private fun send(messages: List<ByteArray>) {
        outbox.queue(messages)
        flush()
    }

    private fun flush() {
        if (outbox.flush(channel) == Flush.CLOSED && !ended) {
            share.onSessionEnded()
            ended = true
            channel.setOnMessage(null)
            onEnded(null)
        }
    }

    /** Ends here: sends [tell] if given (best effort), then closes the channel. */
    private fun end(tell: StopCode?, fromComputer: StopCode?) {
        if (ended) return
        ended = true
        if (tell != null) {
            // The stop goes after anything already queued, never ahead of a half frame.
            outbox.queue(listOf(CameraWire.stop(tell)))
            outbox.flush(channel)
        }
        channel.setOnMessage(null)
        channel.close()
        onEnded(fromComputer)
    }

    override fun toString(): String = "CameraChannel(ended=$ended, share=$share)"
}
