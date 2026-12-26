package org.openplay.app.webcam

import android.Manifest
import android.content.pm.PackageManager
import android.os.SystemClock
import android.test.InstrumentationTestCase
import android.util.Log
import java.util.Collections
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import org.openplay.core.camera.StreamParams

/**
 * The device's own cameras: changing between them while streaming keeps the
 * pictures coming, well inside the 3 seconds after which the computer gives up,
 * and never fails the webcam. Pictures are counted, never looked at or kept.
 * Needs two cameras (an emulator's `-camera-front emulated
 * -camera-back emulated` do).
 */
class CameraSwitchTest : InstrumentationTestCase() {
    fun testChangingTheCameraKeepsThePicturesComing() {
        val context = instrumentation.targetContext
        // UiAutomation.grantRuntimePermission needs API 28.
        instrumentation.uiAutomation.executeShellCommand("pm grant ${context.packageName} ${Manifest.permission.CAMERA}").close()
        val until = SystemClock.elapsedRealtime() + 5_000
        while (context.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED &&
            SystemClock.elapsedRealtime() < until
        ) Thread.sleep(50)
        val cameras = CameraEncoder.cameras(context)
        assertTrue("two cameras needed: $cameras", cameras.size >= 2)
        val (first, second) = cameras.map { it.id }
        val size = CameraEncoder.pickSize(context, 1280, 720)!!
        val frames = AtomicInteger()
        val last = AtomicLong(SystemClock.elapsedRealtime())
        val longest = AtomicLong()
        val failures = AtomicInteger()
        val steps = Collections.synchronizedList(mutableListOf<String>())
        val camera = CameraEncoder(
            context,
            first,
            onFrame = {
                val now = SystemClock.elapsedRealtime()
                val gap = now - last.getAndSet(now)
                if (frames.incrementAndGet() > 1) longest.accumulateAndGet(gap, ::maxOf)
            },
            onFailed = { failures.incrementAndGet() },
            log = { steps += it },
        )
        fun more(n: Int) {
            val want = frames.get() + n
            val until = SystemClock.elapsedRealtime() + 10_000
            while (frames.get() < want && SystemClock.elapsedRealtime() < until) Thread.sleep(20)
            assertTrue("no pictures after $steps", frames.get() >= want)
        }
        assertTrue(camera.open(StreamParams.of("h264", size.width.toLong(), size.height.toLong(), 30, 2_500)))
        try {
            more(20)
            camera.use(second)
            more(30)
            camera.use(first)
            more(30)
            // Quick taps end on the last one picked.
            camera.use(second)
            camera.use(first)
            camera.use(second)
            Thread.sleep(1_500)
            more(20)
            assertEquals("camera: opening number $second", steps.last { "opening number" in it })
        } finally {
            camera.close()
        }
        Log.i("OpenPlayTest", "cameras=$cameras size=$size longest gap=${longest.get()} ms steps=$steps")
        assertEquals("failed: $steps", 0, failures.get())
        assertFalse(camera.isOpen)
        assertTrue("longest gap ${longest.get()} ms", longest.get() < 3_000)
        // Closed for good: nothing arrives any more.
        Thread.sleep(500)
        val after = frames.get()
        Thread.sleep(700)
        assertEquals(after, frames.get())
    }
}
