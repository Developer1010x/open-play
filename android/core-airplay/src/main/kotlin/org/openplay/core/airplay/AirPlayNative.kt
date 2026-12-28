package org.openplay.core.airplay

import java.io.File
import java.nio.ByteBuffer

/**
 * The native methods of `crates/protocols/openplay-airplay-rx-jni`
 * (`src/jni_api.rs`, one `Java_org_openplay_core_airplay_AirPlayNative_*`
 * function each). The class name, the package and every signature must match
 * those symbols exactly, or the JVM cannot bind them. The rules are in that
 * crate's `facade.rs`.
 *
 * A failure throws `RuntimeException("Rust error: openplay airplay error <n>
 * <NAME>")`, a panic `RuntimeException("Rust panic: ...")`; neither message
 * holds a code, a key or a device name.
 *
 * Nothing is loaded by itself: call [load] once with the library's absolute
 * path. On Android that is the file in `applicationInfo.nativeLibraryDir`.
 */
object AirPlayNative {
    const val LIBRARY = "libopenplay_airplay_rx_jni.so"

    /** AirPlay's usual control port; if taken, the receiver uses a free one. */
    const val DEFAULT_PORT = 7000

    @Volatile
    private var loadedFrom: String? = null

    /**
     * Loads the JNI library from an absolute path. A second call with the same path does nothing; another path is
     * an error.
     */
    @Synchronized
    fun load(library: File) {
        require(library.isAbsolute) { "the JNI library path must be absolute" }
        val path = library.canonicalPath
        loadedFrom?.let {
            check(it == path) { "the JNI library is already loaded from another path" }
            return
        }
        System.load(path)
        loadedFrom = path
    }

    val isLoaded: Boolean get() = loadedFrom != null

    /**
     * Opens the control port and announces the receiver. Nothing can cast
     * before a person answers an [AirPlayEvent.Ask] with [decide].
     *
     * [name]: UTF-8. [secret]: the 32 bytes of [identitySecret] from an earlier
     * run, or empty to make an identity. [remembered]: UTF-8 lines of
     * `hex key<TAB>name`, as [AirPlayEvent.Remember] gave them. [maxHoldMs]:
     * the most delay added for even motion; 0 shows frames on arrival. [trace]:
     * report each request as an [AirPlayEvent.Trace], for a test log.
     */
    @JvmStatic external fun start(
        name: ByteArray,
        port: Int,
        secret: ByteArray,
        remembered: ByteArray,
        width: Int,
        height: Int,
        maxFps: Int,
        maxHoldMs: Int,
        trace: Boolean,
    ): Long

    /** Closes every connection; every prompt is Deny. The handle is then unknown. */
    @JvmStatic external fun stop(handle: Long)

    /** The control port in use, which may not be the one asked for in [start]. */
    @JvmStatic external fun port(handle: Long): Int

    /** Store it app-private and pass it to the next [start]. Never log it. */
    @JvmStatic external fun identitySecret(handle: Long): ByteArray

    /** One event line for [AirPlayEvent.parse], waiting up to [timeoutMs]; empty: none yet. */
    @JvmStatic external fun nextEvent(handle: Long, timeoutMs: Int): ByteArray

    /** The person's answer. False if that prompt is no longer up. */
    @JvmStatic external fun decide(handle: Long, ticket: Long, allow: Boolean): Boolean

    /**
     * Copies the next H.264 access unit (Annex B) into [buffer], a direct
     * buffer, from its start, waiting up to [timeoutMs]. Returns its length, 0
     * for none yet. [meta] (two longs): the sender's time in nanoseconds, and 1
     * if the frame carries SPS and PPS. Throws FRAME_TOO_LARGE if it does not fit.
     */
    @JvmStatic external fun nextFrame(handle: Long, buffer: ByteBuffer, meta: LongArray, timeoutMs: Int): Int

    /**
     * When to show a decoded frame stamped [senderNs], on `System.nanoTime()`'s
     * clock ([nowNs]): pass the result to `MediaCodec.releaseOutputBuffer`.
     */
    @JvmStatic external fun releaseAt(handle: Long, senderNs: Long, nowNs: Long): Long

    /** The decoder failed: drop what waits for it and start again from a keyframe. */
    @JvmStatic external fun decoderReset(handle: Long)

    /** Frames a second, bits a second, jitter (us), late, dropped, hold (us). */
    @JvmStatic external fun stats(handle: Long): LongArray
}
