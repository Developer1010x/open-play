package org.openplay.core.camera

import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.Outcome
import org.openplay.core.abilities.PromptId
import org.openplay.core.abilities.RequestError
import org.openplay.core.abilities.RequestResult
import org.openplay.core.abilities.Scope

/**
 * The receiving end of Camera Link, the computer's, rule for rule: a port of
 * `crates/abilities/openplay-abilities/src/camera_link/session.rs`, replayed
 * step by step against `fixtures/camera/session.json`.
 *
 * The phone does not run this; it runs [CameraShare]. It is here so that the
 * phone's end is tested in one JVM against the same rules the computer applies
 * (`CameraShareTest`): nothing the phone sends may be refused by this.
 *
 * `Idle -> Asked -> Allowed -> Streaming -> Stopped`. A frame is accepted only
 * while streaming, from the device that owns the session, with
 * [Ability.CAMERA] granted for this session after a person's Allow. A second
 * device gets [AskError.Busy]; ending a session for one device never touches
 * another's. There is no timeout that accepts. Not thread-safe.
 */

/** Frames held between the phone and the device (Rust's `QUEUE_FRAMES`). */
const val QUEUE_FRAMES: Int = 8

/** Why a session ended. After any of these the device is closed and the grant is gone. */
enum class StopReason(val rustName: String) {
    /** The person pressed Deny. */
    DENIED("denied"),

    /** Stop on either device. */
    STOPPED("stopped"),

    /** The phone left, the session ended, or the phone was forgotten. */
    SESSION_ENDED("session_ended"),

    /** The grant disappeared while streaming. */
    REVOKED("revoked"),

    /** No frame for the watchdog's stall limit. */
    STALLED("stalled"),

    /** Too many bad frames in a row. */
    MISBEHAVING("misbehaving"),

    /** The device (the computer's virtual camera, the phone's camera) refused to open or failed. */
    DEVICE_FAILED("device_failed"),
}

/** Where a Camera Link session stands: Idle, Asked, Allowed, Streaming, then Stopped. */
sealed interface CameraState {
    /** No session. */
    data object Idle : CameraState

    /** A prompt is on screen (computer) or awaited (phone). No frame is accepted. */
    data object Asked : CameraState

    /** A person said yes; the device is not open yet. */
    data object Allowed : CameraState

    /** The device is open and frames are accepted. */
    data object Streaming : CameraState

    /** The session ended; [reason] says why. */
    data class Stopped(val reason: StopReason) : CameraState
}

/** Why the device may not be used. Rust's `DeviceError`, less the path check, which is the computer's. */
enum class DeviceError(val rustName: String) {
    NONE_CHOSEN("none_chosen"),
    NOT_CHOSEN("not_chosen"),
    NOT_LOOPBACK("not_loopback"),
    ALREADY_OPEN("already_open"),
    IO("io"),
}

/**
 * The computer's virtual camera (Rust's `VirtualCamera` with its
 * `DevicePolicy`): [refusal] is the policy check, asked before [open].
 */
interface CameraSink {
    val isOpen: Boolean

    /** Why this device may not be opened (not the one chosen, not a loopback), or null. */
    fun refusal(): DeviceError?

    /** Opens the device for this stream. Null on success. */
    fun open(params: StreamParams): DeviceError?

    /** Writes one frame to the device. Null on success. */
    fun write(frame: ByteArray): DeviceError?

    fun close()
}

/** Why [CameraLink.ask] opened no prompt. */
sealed interface AskError {
    /** Another phone has a session, or another prompt is open. Never replaced. */
    data object Busy : AskError

    /** The ability request itself was refused; [error] is the reason [Abilities.request] gave. */
    data class Request(val error: RequestError) : AskError
}

/** What [CameraLink.ask] did. */
sealed interface AskResult {
    /** The prompt is open; answer it with [CameraLink.decide]. */
    data class Asked(val prompt: PromptId) : AskResult

    /** No prompt; [error] says why. */
    data class Refused(val error: AskError) : AskResult
}

/** What [CameraLink.decide] did. STALE: the answer was not for this session's prompt, and changed nothing. */
enum class DecideResult { STALE, ALLOWED, DENIED }

/** What [CameraLink.start] did. */
sealed interface StartResult {
    /** The device is open; frames are accepted from now on. */
    data object Started : StartResult

    /** The start did not come from the phone that was allowed. Nothing changed. */
    data object NotAllowed : StartResult

    /** The device was refused or did not open, and the session ended. */
    data class Device(val error: DeviceError) : StartResult
}

/** What [CameraLink.onFrame] did with one frame. */
sealed interface FrameResult {
    /** The frame is in the queue for the device. */
    data object Accepted : FrameResult

    /** No session is streaming. The frame was ignored. */
    data object NotStreaming : FrameResult

    /** From a device other than the one that owns the session. Ignored. */
    data object NotOwner : FrameResult

    /** The watchdog refused this frame; the session goes on. */
    data class Refused(val why: FrameRefused) : FrameResult

    /** The frame ended the session. */
    data class Ended(val reason: StopReason) : FrameResult
}

/**
 * One Camera Link session on the computer's side: the prompt, the device and the frames of the phone that owns it.
 * The rules are in the comment at the top of this file.
 */
class CameraLink(
    private val sink: CameraSink,
    private val cfg: WatchdogConfig = WatchdogConfig(),
) {
    private class Owner(val deviceId: String, val displayName: String, var prompt: PromptId?)

    var state: CameraState = CameraState.Idle
        private set
    private var owner: Owner? = null

    var queue: FrameQueue = FrameQueue(QUEUE_FRAMES)
        private set
    var watchdog: Watchdog? = null
        private set

    private val isActive: Boolean
        get() = state == CameraState.Asked || state == CameraState.Allowed || state == CameraState.Streaming

    /**
     * The "camera is on" text, or null. On while streaming, and also whenever the
     * device itself is open, so a bug in the state cannot hide a live camera.
     */
    val indicator: String?
        get() {
            if (state != CameraState.Streaming && !sink.isOpen) return null
            return "${owner?.displayName ?: "A device"}'s camera is on"
        }

    val isCameraOn: Boolean get() = indicator != null

    /**
     * A phone asks to be the camera (the `ability` request on signaling). On
     * success the prompt is open; nothing is allowed. The stream parameters come
     * later, in the `camera` channel's start message ([CameraWire]).
     */
    fun ask(abilities: Abilities, deviceId: String, displayName: String): AskResult {
        if (isActive) return AskResult.Refused(AskError.Busy)
        // Every camera session needs its own Allow: drop a leftover grant.
        abilities.stop(deviceId, Ability.CAMERA)
        val id = when (val r = abilities.request(deviceId, displayName, Ability.CAMERA, Scope.SESSION)) {
            is RequestResult.Prompted -> r.prompt.id
            is RequestResult.Refused ->
                return AskResult.Refused(if (r.error == RequestError.Busy) AskError.Busy else AskError.Request(r.error))
        }
        owner = Owner(deviceId, displayName, id)
        queue = FrameQueue(QUEUE_FRAMES)
        watchdog = null
        state = CameraState.Asked
        return AskResult.Asked(id)
    }

    /** The person's answer. Only an answer to our own prompt does anything. */
    fun decide(abilities: Abilities, id: PromptId, allow: Boolean): DecideResult {
        if (state != CameraState.Asked || owner?.prompt != id) return DecideResult.STALE
        return when (val o = abilities.decide(id, allow)) {
            Outcome.Stale -> DecideResult.STALE
            is Outcome.Denied -> {
                finish(abilities, StopReason.DENIED)
                DecideResult.DENIED
            }
            is Outcome.Granted -> {
                if (o.grant.ability != Ability.CAMERA) {
                    // Not possible for our prompt; never trust it as ours.
                    abilities.stop(o.grant.deviceId, o.grant.ability)
                    finish(abilities, StopReason.DENIED)
                    return DecideResult.DENIED
                }
                owner?.prompt = null
                state = CameraState.Allowed
                DecideResult.ALLOWED
            }
        }
    }

    /**
     * [deviceId] sent the start message with [params]: open the device and
     * start accepting frames. Only the phone that was allowed can start; another
     * phone's start changes nothing. A refused device ends the session.
     */
    fun start(abilities: Abilities, deviceId: String, params: StreamParams, now: Long): StartResult {
        val o = owner
        if (o == null || o.deviceId != deviceId || state != CameraState.Allowed) return StartResult.NotAllowed
        if (!abilities.isGranted(o.deviceId, Ability.CAMERA)) {
            finish(abilities, StopReason.REVOKED)
            return StartResult.NotAllowed
        }
        val err = sink.refusal() ?: sink.open(params)
        if (err != null) {
            finish(abilities, StopReason.DEVICE_FAILED)
            return StartResult.Device(err)
        }
        watchdog = Watchdog(cfg, params, now)
        state = CameraState.Streaming
        return StartResult.Started
    }

    /** A frame from [deviceId]. Accepted only while streaming, from the owner, with the grant held. */
    fun onFrame(abilities: Abilities, deviceId: String, frame: Frame, now: Long): FrameResult {
        val o = owner?.takeIf { isActive } ?: return FrameResult.NotStreaming
        if (o.deviceId != deviceId) return FrameResult.NotOwner
        if (state != CameraState.Streaming) return FrameResult.NotStreaming
        if (!abilities.isGranted(deviceId, Ability.CAMERA)) {
            finish(abilities, StopReason.REVOKED)
            return FrameResult.Ended(StopReason.REVOKED)
        }
        val dog = watchdog ?: return FrameResult.NotStreaming
        val refused = dog.admit(frame.size, now)
        if (refused != null) {
            if (dog.isMisbehaving) {
                finish(abilities, StopReason.MISBEHAVING)
                return FrameResult.Ended(StopReason.MISBEHAVING)
            }
            return FrameResult.Refused(refused)
        }
        queue.push(frame)
        return FrameResult.Accepted
    }

    /** Write queued frames to the device. Returns how many. A failed write ends the session. */
    fun pump(abilities: Abilities): Int {
        if (state != CameraState.Streaming || revokedElsewhere(abilities)) return 0
        var written = 0
        while (true) {
            val frame = queue.pop() ?: break
            if (sink.write(frame.bytes()) != null) {
                finish(abilities, StopReason.DEVICE_FAILED)
                break
            }
            written += 1
        }
        return written
    }

    /** Ends a streaming session whose grant is gone, so the device never stays open on a dead grant. */
    private fun revokedElsewhere(abilities: Abilities): Boolean {
        val granted = owner?.let { abilities.isGranted(it.deviceId, Ability.CAMERA) } == true
        if (state == CameraState.Streaming && !granted) {
            finish(abilities, StopReason.REVOKED)
            return true
        }
        return false
    }

    /** Call on a timer. Ends a stream whose grant is gone or that has gone quiet. Returns whether it did. */
    fun tick(abilities: Abilities, now: Long): Boolean {
        if (revokedElsewhere(abilities)) return true
        if (state == CameraState.Streaming && watchdog?.isStalled(now) == true) {
            finish(abilities, StopReason.STALLED)
            return true
        }
        return false
    }

    /** Stop, pressed on either device. Only the owner's stop does anything. */
    fun stop(abilities: Abilities, deviceId: String): Boolean = endFor(abilities, deviceId, StopReason.STOPPED)

    /** The session with [deviceId] ended or it was forgotten. Only the owner's matters. */
    fun endSession(abilities: Abilities, deviceId: String): Boolean =
        endFor(abilities, deviceId, StopReason.SESSION_ENDED)

    private fun endFor(abilities: Abilities, deviceId: String, why: StopReason): Boolean {
        val mine = isActive && owner?.deviceId == deviceId
        if (mine) finish(abilities, why)
        return mine
    }

    /** The one way out: close the device, revoke the grant, remove our prompt, drop queued frames. */
    private fun finish(abilities: Abilities, why: StopReason) {
        sink.close()
        owner?.let { o ->
            owner = null
            abilities.stop(o.deviceId, Ability.CAMERA)
            if (o.prompt != null) abilities.withdraw(o.deviceId)
        }
        queue.clear()
        watchdog = null
        state = CameraState.Stopped(why)
    }

    /** No frame, no name: the state and counters only. */
    override fun toString(): String = "CameraLink(state=$state, queue=${queue.counters})"
}
