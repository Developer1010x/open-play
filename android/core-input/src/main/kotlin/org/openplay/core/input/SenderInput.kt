package org.openplay.core.input

import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.InputEvent
import java.util.TreeSet

/**
 * Proof that the computer granted [Ability.INPUT] and proved itself over the
 * authenticated session (`AuthenticatedGranted` in `input/sender.rs`). One
 * arming uses it up: Rust moves it, so here a second use throws.
 */
class AuthenticatedGranted private constructor() {
    private var used = false

    internal fun consume() {
        check(!used) { "this grant was already used to arm" }
        used = true
    }

    override fun toString(): String = "AuthenticatedGranted { .. }"

    companion object {
        /**
         * [proofVerified] is the phone's own check of the computer's proof (the
         * one it makes before trusting a `SessionAccept`). Null for anything but
         * a verified Input grant.
         */
        fun of(ability: Ability, proofVerified: Boolean): AuthenticatedGranted? =
            if (ability == Ability.INPUT && proofVerified) AuthenticatedGranted() else null
    }
}

/** The states of [SenderInput]. */
enum class SenderState { IDLE, ARMED, CAPTURING, RELEASED }

/** Why [SenderInput.arm] or [SenderInput.beginCapture] changed nothing. */
enum class SenderError { NOT_ARMED, ALREADY_ARMED }

/**
 * An event captured here, to send to the computer. There is no way to turn
 * it into an event to play here. Its `toString` holds no key, button or delta.
 */
class OutboundInput internal constructor(val event: InputEvent) {
    override fun equals(other: Any?): Boolean = other is OutboundInput && other.event == event

    override fun hashCode(): Int = event.hashCode()

    override fun toString(): String = "OutboundInput { .. }"
}

/**
 * The sending half's switch (`SenderInput` in `input/sender.rs`): Idle,
 * Armed, Capturing, Released. Armed needs an [AuthenticatedGranted]; Released
 * is reached locally, with no message to the computer first. It plays nothing.
 */
class SenderInput {
    var state: SenderState = SenderState.IDLE
        private set

    /**
     * What was sent as pressed and not yet as released, in Rust's order for
     * `(is_button, code)`: keys before buttons, each by unsigned code.
     */
    private val down = TreeSet<Long>()

    /** Null on success. A used grant throws [IllegalStateException]. */
    fun arm(granted: AuthenticatedGranted): SenderError? {
        granted.consume()
        return when (state) {
            SenderState.IDLE, SenderState.RELEASED -> {
                state = SenderState.ARMED
                null
            }
            else -> SenderError.ALREADY_ARMED
        }
    }

    /** The touch went to the computer: start sending. Null on success. */
    fun beginCapture(): SenderError? {
        if (state != SenderState.ARMED) return SenderError.NOT_ARMED
        state = SenderState.CAPTURING
        return null
    }

    /**
     * The event to send, only while capturing. Remembers which keys and
     * buttons it sent as down. Past [InputLimits.MAX_HELD] a new press is not sent.
     */
    fun capture(event: InputEvent): OutboundInput? {
        if (state != SenderState.CAPTURING) return null
        val tracked = tracked(event)
        if (tracked != null) {
            val (slot, pressed) = tracked
            if (pressed) {
                if (down.size >= InputLimits.MAX_HELD && slot !in down) return null
                down.add(slot)
            } else {
                down.remove(slot)
            }
        }
        return OutboundInput(event)
    }

    /** True if [event] is the release of a key or button sent as down. */
    internal fun releasesHeld(event: InputEvent): Boolean {
        val (slot, pressed) = tracked(event) ?: return false
        return !pressed && slot in down
    }

    /** True if any key or button was sent as down and not yet as released. */
    val holdsAny: Boolean get() = down.isNotEmpty()

    /**
     * Give the computer's keyboard and mouse back now, with no round trip.
     * Returns the releases for everything still sent as down, to send if the
     * link is up; the computer also releases by itself. Empty if there was
     * nothing to do.
     */
    fun release(): List<OutboundInput> {
        if (state != SenderState.ARMED && state != SenderState.CAPTURING) return emptyList()
        state = SenderState.RELEASED
        val out = down.map { slot ->
            val code = slot.toInt()
            OutboundInput(
                if (slot ushr 32 == 1L) InputEvent.Button(code, false) else InputEvent.Key(code, false),
            )
        }
        down.clear()
        return out
    }

    override fun toString(): String = "SenderInput { .. }"

    private companion object {
        /** `(is_button, code)` as one sortable number: buttons above every key. */
        fun slot(isButton: Boolean, code: Int): Long =
            (if (isButton) 1L shl 32 else 0L) or (code.toLong() and 0xFFFF_FFFFL)

        fun tracked(event: InputEvent): Pair<Long, Boolean>? = when (event) {
            is InputEvent.Key -> slot(false, event.code) to event.pressed
            is InputEvent.Button -> slot(true, event.code) to event.pressed
            else -> null
        }
    }
}
