package org.openplay.core.media

import android.os.SystemClock
import android.test.InstrumentationTestCase
import android.test.InstrumentationTestRunner
import android.util.Log
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.validate
import org.webrtc.VideoSink

/**
 * A0 interop: [ReceiverMedia] answers the offer of the real sender pipeline
 * (`crates/media/openplay-pipeline/examples/offer_to_android.rs`, x264 and
 * `webrtcbin`), with `SignalingMessage` JSON lines over TCP in place of the TLS
 * signaling server. Run only when asked:
 *
 * ```
 * adb shell am instrument -w -e class org.openplay.core.media.InteropTest \
 *   -e offerHost 10.0.2.2 -e offerPort 47999 -e seconds 20 \
 *   org.openplay.core.media.test/android.test.InstrumentationTestRunner
 * ```
 *
 * It prints `A0 interop ...` to logcat (tag OpenPlayA0): first-frame time, fps,
 * decode time, bitrate, and this process's CPU while receiving.
 */
class InteropTest : InstrumentationTestCase() {
    fun testAnswersTheRustSendersOffer() {
        val args = (instrumentation as? InstrumentationTestRunner)?.arguments
        val host = args?.getString("offerHost")
        if (host == null) {
            Log.i(TAG, "A0 interop skipped: no offerHost argument")
            return
        }
        val port = args!!.getString("offerPort")?.toInt() ?: 47999
        val seconds = args.getString("seconds")?.toLong() ?: 20

        val engine = MediaEngine.create(instrumentation.targetContext)
        val socket = Socket()
        socket.connect(InetSocketAddress(host, port), 5000)
        val out = OutputStreamWriter(socket.getOutputStream(), Charsets.UTF_8)
        val input = BufferedReader(InputStreamReader(socket.getInputStream(), Charsets.UTF_8))

        val failure = AtomicReference<String?>(null)
        val firstFrame = CountDownLatch(1)
        val firstFrameMs = AtomicReference(0L)
        val connectedAt = AtomicReference(0L)
        val start = SystemClock.elapsedRealtime()
        val receiver = ReceiverMedia(
            engine,
            signaling = { message ->
                synchronized(out) {
                    out.write(SignalingCodec.encode(message))
                    out.write("\n")
                    out.flush()
                }
            },
            video = VideoSink { },
            listener = object : ReceiverMedia.Listener {
                override fun onConnected() { connectedAt.compareAndSet(0L, SystemClock.elapsedRealtime() - start) }

                override fun onFirstFrame(msSinceOffer: Long, width: Int, height: Int) {
                    firstFrameMs.set(msSinceOffer)
                    Log.i(TAG, "A0 interop first_frame size=${width}x$height")
                    firstFrame.countDown()
                }

                override fun onFailed(reason: String) {
                    failure.set(reason)
                    firstFrame.countDown()
                }
            },
            log = { Log.i(TAG, it) },
        )
        val reader = Thread {
            try {
                while (true) {
                    val line = input.readLine() ?: break
                    val message = SignalingCodec.decode(line)
                    try {
                        message.validate()
                    } catch (e: org.openplay.core.protocol.ValidationException) {
                        // Dropped, as the signaling servers (Rust and core-net) drop it.
                        // The text names a field and a limit, never content.
                        Log.i(TAG, "A0 interop dropped an invalid message: ${e.message}")
                        continue
                    }
                    receiver.onSessionMessage(message)
                }
            } catch (e: Exception) {
                // A validation error names a field and a limit, never content.
                Log.i(TAG, "A0 interop reader ended: ${e.javaClass.simpleName} ${(e as? org.openplay.core.protocol.ValidationException)?.message.orEmpty()}")
            }
        }.apply { isDaemon = true; start() }

        try {
            assertTrue("no frame within 30 s", firstFrame.await(30, TimeUnit.SECONDS))
            assertNull(failure.get(), failure.get())
            val cpuBefore = cpuTicks()
            val wallBefore = SystemClock.elapsedRealtime()
            // Two samples: the second gives the bitrate over the interval.
            sample(receiver)
            Thread.sleep(seconds * 1000)
            val s = sample(receiver)
            val cpu = (cpuTicks() - cpuBefore) * 1000.0 / TICKS_PER_SECOND / (SystemClock.elapsedRealtime() - wallBefore) * 100
            Log.i(TAG, "A0 interop connected_ms=${connectedAt.get()} first_frame_ms=${firstFrameMs.get()} codec=${s.videoCodec} " +
                "decoder=${s.decoder} frames_decoded=${s.framesDecoded} dropped=${s.framesDropped} fps=${s.framesPerSecond} " +
                "decode_ms=${"%.2f".format(s.decodeMsPerFrame)} size=${s.width}x${s.height} kbps=${"%.0f".format(s.bitrateKbps)} " +
                "audio_bytes=${s.audioBytes} lost=${s.packetsLost} cpu_percent_one_core=${"%.0f".format(cpu)} cores=${Runtime.getRuntime().availableProcessors()}")
            assertNull(failure.get(), failure.get())
            assertEquals("video/H264", s.videoCodec)
            assertTrue("too few frames decoded: ${s.framesDecoded}", s.framesDecoded >= 30)
        } finally {
            receiver.close()
            socket.close()
            reader.join(2000)
            engine.close()
        }
    }

    private fun sample(receiver: ReceiverMedia): MediaStats {
        val got = AtomicReference<MediaStats>()
        val latch = CountDownLatch(1)
        receiver.stats { got.set(it); latch.countDown() }
        assertTrue(latch.await(5, TimeUnit.SECONDS))
        return got.get()
    }

    /** utime + stime of this process, in clock ticks (`/proc/self/stat`, fields 14 and 15). */
    private fun cpuTicks(): Long {
        val stat = java.io.File("/proc/self/stat").readText()
        val fields = stat.substringAfterLast(')').trim().split(' ')
        // After the command name, field 3 is index 0; utime is field 14, stime 15.
        return fields[11].toLong() + fields[12].toLong()
    }

    companion object {
        const val TAG = "OpenPlayA0"
        const val TICKS_PER_SECOND = 100.0
    }
}
