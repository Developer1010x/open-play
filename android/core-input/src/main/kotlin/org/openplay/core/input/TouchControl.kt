package org.openplay.core.input

import org.openplay.core.abilities.InputEvent

/** Where outgoing events go: the transport, once there is one. */
fun interface InputSink {
    fun send(input: OutboundInput)
}

/**
 * Touch control of the computer from the phone (#199), the sending half:
 * [TouchTrackpad] makes events from touches, [SenderInput] decides whether
 * they go out and remembers what was sent as down, and this class adds the
 * phone's own rules:
 *
 * - **Stop and revoke** give the computer's controls back at once, and send
 *   the release of everything sent as down.
 * - **Losing the link** (Wi-Fi dropped, the channel closed) does the same
 *   locally and sends nothing, because nothing can be sent; the computer
 *   releases by itself after [InputLimits.WATCHDOG_RELEASE_MS] with no input.
 *   A new grant is needed to go again, and nothing held survives it.
 * - **The host's watchdog, mirrored:** a button held with nothing sent for
 *   [InputLimits.WATCHDOG_RELEASE_MS] has been released by the computer, so the
 *   phone ends that drag and sends the release (the computer drops it if it
 *   was first).
 * - **Its own budget:** at most half the host's budget per window for each
 *   class (key, button, motion), so that two of the phone's windows never
 *   fill one of the host's; a press or motion over it is not sent. A release
 *   of something sent as down is always sent; the release of a press that
 *   was not sent never is.
 *
 * Every function takes the time now from the caller ([tick] from a timer).
 * Not thread-safe: call it from one thread. Nothing here logs, and no
 * `toString` holds an event.
 */
class TouchControl(
    private val sink: InputSink,
    picture: ContentRect,
    private val trackpad: TouchTrackpad = TouchTrackpad(picture),
) {
    private val sender = SenderInput()
    private var lastSent = 0L
    private var windowStart = Long.MIN_VALUE
    private val counts = IntArray(3)

    val state: SenderState get() = sender.state

    /** Arms with the computer's verified grant. Null on success. */
    fun arm(granted: AuthenticatedGranted): SenderError? {
        val error = sender.arm(granted)
        if (error == null) trackpad.reset()
        return error
    }

    /** "Send touch to computer" is on and the picture is shown: start sending. */
    fun start(now: Long): SenderError? {
        val error = sender.beginCapture()
        if (error == null) lastSent = now
        return error
    }

    /** A touch report from the view. Ignored unless capturing; otherwise the trackpad's events for it are sent. */
    fun onTouch(touch: Touch, now: Long) {
        if (sender.state != SenderState.CAPTURING) return
        emitAll(trackpad.onTouch(touch, now), now)
    }

    /**
     * A key from the phone's keyboard field: [code] is a Linux evdev key code.
     * The same rules as touch: sent only while capturing and within the phone's
     * budget, and a release only for a key that was sent as down. The host's
     * allowlist and chord rules still decide what it plays.
     */
    fun onKey(code: Int, pressed: Boolean, now: Long) {
        if (sender.state != SenderState.CAPTURING) return
        emit(InputEvent.Key(code, pressed), now)
    }

    /** Call often (a frame timer). */
    fun tick(now: Long) {
        if (sender.state != SenderState.CAPTURING) return
        if (sender.holdsAny && now - lastSent >= InputLimits.WATCHDOG_RELEASE_MS) {
            emitAll(trackpad.cancel(), now)
            return
        }
        emitAll(trackpad.tick(now), now)
    }

    /** The picture moved: a gesture in progress ends with a release. */
    fun layoutChanged(rect: ContentRect, now: Long) {
        val releases = trackpad.layoutChanged(rect)
        if (sender.state == SenderState.CAPTURING) emitAll(releases, now)
    }

    /** The person pressed Stop on the phone. Sends the releases. */
    fun stop() = releaseAndSend()

    /** The computer stopped or revoked touch control. Sends the releases. */
    fun revoked() = releaseAndSend()

    /**
     * The link is gone. Releases locally and sends nothing. Returns how many
     * releases could not be sent (for a status line; the computer releases them).
     */
    fun channelLost(): Int {
        trackpad.reset()
        return sender.release().size
    }

    private fun releaseAndSend() {
        trackpad.reset()
        for (out in sender.release()) sink.send(out)
    }

    private fun emitAll(events: List<InputEvent>, now: Long) {
        for (e in events) emit(e, now)
    }

    private fun emit(event: InputEvent, now: Long) {
        val release = (event is InputEvent.Button && !event.pressed) || (event is InputEvent.Key && !event.pressed)
        if (release) {
            if (!sender.releasesHeld(event)) return
            charge(event, now)
        } else if (!charge(event, now)) {
            return
        }
        val out = sender.capture(event) ?: return
        lastSent = now
        sink.send(out)
    }

    /** Counts [event] in this window; false if it is over the phone's budget. */
    private fun charge(event: InputEvent, now: Long): Boolean {
        if (windowStart == Long.MIN_VALUE || now - windowStart >= InputLimits.WINDOW_MS || now < windowStart) {
            windowStart = now
            counts.fill(0)
        }
        val (slot, budget) = when (event) {
            is InputEvent.Key -> 0 to InputLimits.KEY_BUDGET
            is InputEvent.Button -> 1 to InputLimits.BUTTON_BUDGET
            else -> 2 to InputLimits.MOTION_BUDGET
        }
        if (counts[slot] >= budget / 2) return false
        counts[slot]++
        return true
    }

    override fun toString(): String = "TouchControl { .. }"
}
