package org.openplay.core.protocol

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToLong

/** Running totals of the incoming video, as `inbound-rtp` reports them. */
data class NetworkSample(
    val packetsReceived: Long,
    /** Can go down: duplicates. */
    val packetsLost: Long,
    val jitterMs: Double,
    val bytesReceived: Long,
    /** A monotonic clock when the stats were read. */
    val atMs: Long,
)

/** A new target for the sender's encoder. */
data class BitrateTarget(val kbps: UInt, val reason: BitrateHintReason)

/**
 * The most a cast to a screen of this size has a use for: 4 kbps for each 1000
 * pixels keeps text sharp at 30 frames a second without flooding the Wi-Fi.
 */
fun Resolution.maxKbps(): UInt = (width.toLong() * height.toLong() * 4 / 1000).coerceIn(2000, 8000).toUInt()

/**
 * What the sender should encode at, from what the network did to the video: a
 * port of `BitrateController` in `openplay-pipeline/src/bitrate.rs`, whose module
 * docs give the rules and the reasons. `fixtures/bitrate/trace.csv`, written by a
 * Rust test, is replayed against this one, so a change on one side fails.
 *
 * Feed [update] about every [SAMPLE_MS]. One thread.
 */
class BitrateController(maxKbps: UInt) {
    private val maxKbps = maxKbps.toLong()
    private val floorKbps = min(DEFAULT_FLOOR_KBPS, this.maxKbps)
    private var target = this.maxKbps
    private var backTo = this.maxKbps
    private var previous: NetworkSample? = null
    private var badStreak = 0
    private var cleanStreak = 0
    private var cooldown = 0
    private var doubted = false

    /** Steps down for delay alone since the last clean or lossy sample, and the target before them. */
    private var delaySteps = 0
    private var beforeDelay = this.maxKbps

    /** Those steps cured nothing: jitter says nothing about this link. */
    private var ignoreDelay = false

    /** The same for loss that is not severe: steps since the last step up, and the target before them. */
    private var lossSteps = 0
    private var beforeLoss = this.maxKbps
    private var ignoreMildLoss = false

    /** Takes one sample. A target only when it should be sent. */
    fun update(sample: NetworkSample): BitrateTarget? {
        val before = previous
        previous = sample
        if (before == null) return null
        val seconds = (sample.atMs - before.atMs) / 1000.0
        if (seconds > 2 * SAMPLE_MS / 1000.0 || seconds <= 0) {
            doubted = false
            return null
        }
        val wasDoubted = doubted
        doubted = false
        if (cooldown > 0) {
            cooldown--
            badStreak = 0
            cleanStreak = 0
            return null
        }
        val received = max(0, sample.packetsReceived - before.packetsReceived)
        val lost = max(0, sample.packetsLost - before.packetsLost)
        val total = received + lost
        if (total < MIN_PACKETS) return null
        val loss = lost.toDouble() / total
        val delivered = max(0, sample.bytesReceived - before.bytesReceived) * 8.0 / 1000.0 / seconds
        val sent = delivered / max(1.0 - loss, Math.ulp(1.0))

        val severe = loss >= LOSS_SEVERE
        val delayed = sample.jitterMs >= JITTER_BAD_MS && !ignoreDelay
        if (severe || delayed) {
            // The link itself is in trouble: its losses count again.
            ignoreMildLoss = false
            lossSteps = 0
        }
        val clean = loss < LOSS_BAD && (sample.jitterMs < JITTER_CLEAN_MS || ignoreMildLoss)
        if (delayed || (loss >= LOSS_BAD && !ignoreMildLoss)) {
            badStreak++
            cleanStreak = 0
        } else if (clean) {
            cleanStreak++
            badStreak = 0
        } else {
            badStreak = 0
            cleanStreak = 0
        }

        val now = target.toDouble()
        val wanted: Double
        val back: Double
        val reason: BitrateHintReason
        if (loss >= LOSS_BAD) ignoreDelay = false
        if (loss >= LOSS_BAD || clean) delaySteps = 0
        if (delaySteps >= DELAY_STEPS_IN_VAIN && badStreak >= BAD_TO_STEP_DOWN) {
            ignoreDelay = true
            delaySteps = 0
            reason = BitrateHintReason.RECOVERY
            wanted = max(beforeDelay * STEP_DOWN_MILD, now)
            back = wanted
        } else if (lossSteps >= LOSS_STEPS_IN_VAIN && badStreak >= BAD_TO_STEP_DOWN) {
            ignoreMildLoss = true
            lossSteps = 0
            reason = BitrateHintReason.RECOVERY
            wanted = max(beforeLoss * STEP_DOWN_MILD, now)
            back = wanted
        } else if (severe || badStreak >= BAD_TO_STEP_DOWN) {
            reason = if (loss >= LOSS_BAD) BitrateHintReason.PACKET_LOSS else BitrateHintReason.HIGH_RTT
            val full = (severe || delayed) && delivered > 0
            val busy = sent >= now * BUSY
            if (full && !busy && wasDoubted) {
                // A trickle from a still screen says little about the link: not in one step.
                doubted = true
                wanted = min(max(delivered * BELOW_CAPACITY, min(now * HALF, STILL_SHARP_KBPS)), now * STEP_DOWN_MILD)
                back = now * BACK_TO
            } else if (full && busy) {
                wanted = min(delivered * BELOW_CAPACITY, now * STEP_DOWN_MILD)
                back = wanted
            } else {
                doubted = full
                wanted = now * STEP_DOWN_MILD
                back = now * BACK_TO
            }
        } else if (cleanStreak >= CLEAN_TO_STEP_UP) {
            reason = BitrateHintReason.RECOVERY
            back = backTo.toDouble()
            wanted = if (now < back * (1 - MIN_CHANGE_FRACTION)) min(now * STEP_BACK, back) else now * STEP_PROBE
        } else {
            return null
        }

        val next = wanted.roundToLong().coerceIn(floorKbps, maxKbps)
        val change = abs(next - target)
        if (change < now * MIN_CHANGE_FRACTION || change == 0L) return null
        if (reason == BitrateHintReason.HIGH_RTT) {
            if (delaySteps == 0) beforeDelay = target
            delaySteps++
        }
        if (reason == BitrateHintReason.PACKET_LOSS && !severe && !delayed) {
            if (lossSteps == 0) beforeLoss = target
            lossSteps++
        } else {
            lossSteps = 0
        }
        backTo = back.roundToLong().coerceIn(floorKbps, maxKbps)
        target = next
        badStreak = 0
        cleanStreak = 0
        if (reason != BitrateHintReason.RECOVERY && !doubted) cooldown = COOLDOWN_SAMPLES
        return BitrateTarget(next.toUInt(), reason)
    }

    companion object {
        /** Milliseconds between two samples. */
        const val SAMPLE_MS = 2000L
        private const val MIN_PACKETS = 30L
        private const val LOSS_BAD = 0.02
        private const val LOSS_SEVERE = 0.10
        private const val JITTER_BAD_MS = 30.0
        private const val JITTER_CLEAN_MS = 15.0
        private const val BAD_TO_STEP_DOWN = 2
        private const val CLEAN_TO_STEP_UP = 3
        private const val COOLDOWN_SAMPLES = 2
        private const val MIN_CHANGE_FRACTION = 0.05
        private const val DEFAULT_FLOOR_KBPS = 500L
        private const val BUSY = 0.7
        private const val STEP_DOWN_MILD = 0.85
        private const val BELOW_CAPACITY = 0.9
        private const val HALF = 0.5
        private const val STILL_SHARP_KBPS = 2000.0
        private const val STEP_BACK = 1.25
        private const val STEP_PROBE = 1.15
        private const val BACK_TO = 0.9
        private const val DELAY_STEPS_IN_VAIN = 3
        private const val LOSS_STEPS_IN_VAIN = 2
    }
}
