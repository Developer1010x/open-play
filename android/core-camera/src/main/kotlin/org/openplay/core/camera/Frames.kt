package org.openplay.core.camera

/**
 * Frames between the camera and the other end: a bounded drop-oldest queue
 * with counters, and a watchdog on size, rate and stalls. A port of
 * `crates/abilities/openplay-abilities/src/camera_link/queue.rs`;
 * `fixtures/camera/frames.json` pins both.
 *
 * Times are milliseconds on a clock the caller gives ("now"), as Rust's
 * `Millis`: a later time minus an earlier one, zero if the clock went back.
 */
internal fun since(now: Long, earlier: Long): Long = if (now > earlier) now - earlier else 0

/** One encoded access unit. Its bytes are never printed. */
class Frame(private val data: ByteArray) {
    val size: Int get() = data.size

    /** The bytes themselves, not a copy: hand them on, never log them. */
    fun bytes(): ByteArray = data

    override fun toString(): String = "Frame { .. }"
}

/** Running counts of a [FrameQueue]. */
data class QueueCounters(
    val pushed: Long = 0,
    val delivered: Long = 0,
    /** Oldest frames thrown away because the queue was full. */
    val droppedOldest: Long = 0,
)

/**
 * Holds at most [capacity] frames. When full the oldest is dropped, because a
 * camera wants the newest picture, and the drop is counted. A capacity of 0 is
 * raised to 1. Not thread-safe.
 */
class FrameQueue(capacity: Int) {
    val capacity: Int = maxOf(capacity, 1)
    private val frames = ArrayDeque<Frame>()

    var counters: QueueCounters = QueueCounters()
        private set

    val size: Int get() = frames.size
    val isEmpty: Boolean get() = frames.isEmpty()

    /** Adds a frame. When the queue is full the oldest frame is dropped and counted. */
    fun push(frame: Frame) {
        var c = counters.copy(pushed = counters.pushed + 1)
        if (frames.size == capacity) {
            frames.removeFirst()
            c = c.copy(droppedOldest = c.droppedOldest + 1)
        }
        frames.addLast(frame)
        counters = c
    }

    /** Takes the oldest frame, or null when the queue is empty. */
    fun pop(): Frame? {
        val f = frames.removeFirstOrNull() ?: return null
        counters = counters.copy(delivered = counters.delivered + 1)
        return f
    }

    /** Drops what is queued (not counted as delivered). Counters stay. */
    fun clear() = frames.clear()

    override fun toString(): String = "FrameQueue(size=$size, $counters)"
}

/** The limits a [Watchdog] applies. */
data class WatchdogConfig(
    /** No accepted frame for this long: the stream is stalled. */
    val stallMs: Long = 3_000,
    /** Largest encoded frame accepted. */
    val maxFrameBytes: Int = 4 * 1024 * 1024,
    /** This many refused frames in a row end the stream. */
    val maxBadInRow: Int = 30,
)

/** Why one frame was not accepted. */
enum class FrameRefused(val rustName: String) {
    EMPTY("empty"),
    TOO_LARGE("too_large"),
    TOO_FAST("too_fast"),
}

/**
 * Checks each frame against the announced stream. Rate: at most `2 * fps`
 * frames in any fixed one-second window (the window restarts at the first
 * frame a second or more after it opened). A refused frame does not reset the
 * stall timer and does not use the window.
 */
class Watchdog(private val cfg: WatchdogConfig, params: StreamParams, now: Long) {
    private val maxPerWindow = params.fps * 2
    private var lastOk = now
    private var windowStart = now
    private var inWindow = 0
    private var badInRow = 0

    var refusedEmpty: Long = 0
        private set
    var refusedLarge: Long = 0
        private set
    var refusedFast: Long = 0
        private set

    /** Judge one frame of [len] bytes arriving at [now]; null when it is accepted. */
    fun admit(len: Int, now: Long): FrameRefused? {
        val verdict = judge(len, now)
        if (verdict == null) {
            badInRow = 0
            lastOk = now
        } else {
            if (badInRow < Int.MAX_VALUE) badInRow += 1
            when (verdict) {
                FrameRefused.EMPTY -> refusedEmpty += 1
                FrameRefused.TOO_LARGE -> refusedLarge += 1
                FrameRefused.TOO_FAST -> refusedFast += 1
            }
        }
        return verdict
    }

    private fun judge(len: Int, now: Long): FrameRefused? {
        if (len <= 0) return FrameRefused.EMPTY
        if (len > cfg.maxFrameBytes) return FrameRefused.TOO_LARGE
        if (since(now, windowStart) >= 1_000) {
            windowStart = now
            inWindow = 0
        }
        if (inWindow >= maxPerWindow) return FrameRefused.TOO_FAST
        inWindow += 1
        return null
    }

    /** Too many refused frames in a row. */
    val isMisbehaving: Boolean get() = badInRow >= cfg.maxBadInRow

    /** No accepted frame for `stallMs`. A clock that went backwards is not a stall. */
    fun isStalled(now: Long): Boolean = since(now, lastOk) >= cfg.stallMs
}
