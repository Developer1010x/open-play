package org.openplay.core.captions

import kotlin.math.sqrt

/**
 * A fixed-capacity queue of samples that drops the **oldest** on overflow (port
 * of `AudioQueue`, crates/media/openplay-captions/src/queue.rs), so a slow
 * recogniser can never make the audio path wait or memory grow. Not thread-safe:
 * [LiveCaptions] locks around it. Replays fixtures/captions/queue.json.
 */
class AudioQueue(capacity: Int) {
    val capacity: Int = maxOf(capacity, 1)
    private val buf = FloatArray(this.capacity)
    private var head = 0
    var size = 0
        private set
    var pushed = 0L
        private set
    var dropped = 0L
        private set
    var popped = 0L
        private set

    /** Adds [samples], dropping the oldest queued audio (or the oldest part of [samples]). */
    fun push(samples: FloatArray, from: Int = 0, to: Int = samples.size) {
        pushed += (to - from)
        var start = from
        if (to - start > capacity) {
            dropped += (to - start - capacity)
            start = to - capacity
        }
        val overflow = maxOf(size + (to - start) - capacity, 0)
        if (overflow > 0) dropOldestUncounted(overflow).also { dropped += overflow }
        for (i in start until to) {
            buf[(head + size) % capacity] = samples[i]
            size++
        }
    }

    /** Takes up to [max] of the oldest samples, in order. */
    fun pop(max: Int): FloatArray {
        val n = minOf(maxOf(max, 0), size)
        val out = FloatArray(n) { buf[(head + it) % capacity] }
        head = (head + n) % capacity
        size -= n
        popped += n
        return out
    }

    /** Drops the oldest [n] samples, counted as dropped. */
    fun dropOldest(n: Int) {
        val k = minOf(maxOf(n, 0), size)
        dropOldestUncounted(k)
        dropped += k
    }

    private fun dropOldestUncounted(n: Int) {
        head = (head + n) % capacity
        size -= n
    }

    override fun toString() = "AudioQueue(len: $size, cap: $capacity)"
}

/**
 * The silence gate (`is_silent`): true when the root mean square of [pcm] is below
 * [threshold]. An empty array is silent. Summed in `Float`, as Rust does.
 */
fun isSilent(pcm: FloatArray, threshold: Float): Boolean {
    if (pcm.isEmpty()) return true
    var sum = 0f
    for (s in pcm) sum += s * s
    return sqrt(sum / pcm.size.toFloat()) < threshold
}
