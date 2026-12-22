package org.openplay.core.input

/**
 * The limits the receiving computer enforces on touch control, from
 * `crates/abilities/openplay-abilities/src/input/limits.rs`, `held.rs` and
 * `keys.rs`. `fixtures/input/limits.json` pins every value on both sides.
 *
 * The phone does not enforce the host's rules for it: the host does that. The
 * phone uses them to send nothing the host would refuse or end the session for.
 */
object InputLimits {
    /** Most keys and buttons one session may hold at once (`MAX_HELD`). */
    const val MAX_HELD: Int = 32

    /** Length of one rate-limit window. */
    const val WINDOW_MS: Long = 1_000

    /** Motion and scroll events the host accepts per window. */
    const val MOTION_BUDGET: Int = 1_000

    /** Key events (press or release) the host accepts per window; more ends the session. */
    const val KEY_BUDGET: Int = 200

    /** Button events (press or release) the host accepts per window; more ends the session. */
    const val BUTTON_BUDGET: Int = 100

    /** The host merges motion and plays it at most this often. */
    const val MOTION_TICK_MS: Long = 8

    /** Largest single motion step the host plays, per axis. */
    const val MAX_MOTION_PER_EVENT: Double = 500.0

    /** Largest merged motion step per host tick, per axis. */
    const val MAX_MOTION_PER_TICK: Double = 1_000.0

    /** Largest single scroll step the host plays, per axis. */
    const val MAX_SCROLL_PER_EVENT: Double = 100.0

    /** First and last mouse button code (`BTN_LEFT` to `BTN_TASK`, Linux evdev). */
    const val BTN_FIRST: Int = 0x110
    const val BTN_LAST: Int = 0x117

    /** `BTN_LEFT`: the only button the phone sends in v1. */
    const val BTN_LEFT: Int = BTN_FIRST

    /**
     * `InputConfig::default().watchdog_release_ms`: the host releases every
     * held key and button when no input event came for this long. Heartbeats
     * do not count.
     */
    const val WATCHDOG_RELEASE_MS: Long = 2_000

    /** The host ends the session when it heard nothing at all for this long. */
    const val WATCHDOG_END_MS: Long = 10_000

    /** The host ends the session after this long with no input event. */
    const val IDLE_END_MS: Long = 10 * 60 * 1000

    /** The host ends a session still starting after this long. */
    const val START_TIMEOUT_MS: Long = 60_000

    /** Windows in a row over the motion budget before the host ends the session. */
    const val FLOOD_WINDOWS: Int = 3
}

/** Why the host refuses an event (`keys.rs`, `Reject`). The session goes on. */
enum class Reject {
    /** The code does not fit a signed 32-bit number. */
    OUT_OF_RANGE,

    /** The code is not on the allowlist. */
    NOT_ALLOWED,

    /** The press would complete a chord that is never played. */
    BLOCKED_CHORD,
}

/**
 * `check_button`: null if the host plays mouse button [code], else why not.
 * [code] is Rust's `u32`, so it is read unsigned.
 */
fun checkButton(code: Int): Reject? = when {
    code < 0 -> Reject.OUT_OF_RANGE
    code in InputLimits.BTN_FIRST..InputLimits.BTN_LAST -> null
    else -> Reject.NOT_ALLOWED
}
