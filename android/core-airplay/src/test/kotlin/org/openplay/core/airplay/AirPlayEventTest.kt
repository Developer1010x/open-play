package org.openplay.core.airplay

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.Test
import java.io.File
import java.net.Socket
import java.nio.ByteBuffer

/**
 * Every event line the Rust facade writes is read by [AirPlayEvent.parse], and anything else is skipped. One test
 * calls the real Rust library and is skipped unless `-Popenplay.airplayJniLib` is given.
 */
class AirPlayEventTest {
    // The lines are the ones `facade::Event::line` writes (its tests pin them).
    @Test
    fun `every event line is read`() {
        val key = "ab".repeat(32)
        assertEquals(AirPlayEvent.Ask(7, "192.0.2.9", ""), AirPlayEvent.parse("ask\t7\t192.0.2.9\t"))
        assertEquals(AirPlayEvent.Ask(8, "192.0.2.9", "Ana's iPhone"), AirPlayEvent.parse("ask\t8\t192.0.2.9\tAna's iPhone"))
        assertEquals(AirPlayEvent.Code(7, "0421"), AirPlayEvent.parse("code\t7\t0421"))
        assertEquals(AirPlayEvent.Clear(7), AirPlayEvent.parse("clear\t7"))
        assertEquals(AirPlayEvent.Remember(key, "Phone"), AirPlayEvent.parse("remember\t$key\tPhone"))
        assertEquals(AirPlayEvent.CastStarted("Evilnameask1"), AirPlayEvent.parse("cast_started\tEvilnameask1"))
        assertEquals(AirPlayEvent.CastStarted(""), AirPlayEvent.parse("cast_started\t"))
        assertEquals(AirPlayEvent.CastEnded, AirPlayEvent.parse("cast_ended"))
        assertEquals(AirPlayEvent.Format(1920, 1080), AirPlayEvent.parse("format\t1920\t1080"))
        assertEquals(AirPlayEvent.Paused, AirPlayEvent.parse("paused"))
        assertEquals(AirPlayEvent.Resumed, AirPlayEvent.parse("resumed"))
        assertEquals(AirPlayEvent.VideoEnded, AirPlayEvent.parse("video_ended"))
        assertEquals(AirPlayEvent.Trace("conn 3 POST /pair-verify body 68 -> 200"), AirPlayEvent.parse("trace\tconn 3 POST /pair-verify body 68 -> 200"))
    }

    @Test
    fun `a line that is not exactly an event is skipped`() {
        for (line in listOf(
            "", "ask", "ask\t7", "ask\tx\tpeer\t", "ask\t7\tpeer", "code\t7", "code\tx\t1234", "clear\t", "clear\t1\t2",
            "remember\tshort\tname", "remember\t${"AB".repeat(32)}\tname", "format\t1\t", "format\t-1\t5", "format\t1\t2\t3",
            "paused\tx", "cast_ended\tx", "allow\t7", "ASK\t7\tp\t",
        )) {
            assertNull(AirPlayEvent.parse(line), line)
        }
    }

    /** Against the real Rust library on this machine; see build.gradle.kts. */
    @Test
    fun `the Rust receiver starts, serves its port and stops`() {
        val path = System.getProperty("openplay.airplayJniLib").orEmpty()
        assumeTrue(path.isNotEmpty(), "no -Popenplay.airplayJniLib: Rust not called")
        AirPlayNative.load(File(path))
        val h = AirPlayNative.start("JVM test".toByteArray(), 0, ByteArray(0), ByteArray(0), 1280, 720, 30, 40, false)
        assertTrue(h > 0)
        val port = AirPlayNative.port(h)
        Socket("127.0.0.1", port).close()
        val secret = AirPlayNative.identitySecret(h)
        assertEquals(32, secret.size)
        // Nothing to report, nobody to answer, no frame: and none of it throws.
        assertEquals(0, AirPlayNative.nextEvent(h, 10).size)
        assertFalse(AirPlayNative.decide(h, 1, true))
        val meta = LongArray(2)
        assertEquals(0, AirPlayNative.nextFrame(h, ByteBuffer.allocateDirect(1024), meta, 10))
        val now = System.nanoTime()
        val at = AirPlayNative.releaseAt(h, 5_000_000_000_000, now)
        assertTrue(at >= now && at - now <= 40_000_000)
        assertEquals(6, AirPlayNative.stats(h).size)
        AirPlayNative.decoderReset(h)

        // The same identity comes back when its secret is passed in.
        val h2 = AirPlayNative.start("JVM test".toByteArray(), 0, secret, ByteArray(0), 1280, 720, 30, 40, false)
        assertTrue(secret.contentEquals(AirPlayNative.identitySecret(h2)))
        AirPlayNative.stop(h2)

        // Bad arguments are exceptions, never crashes.
        val bad = assertThrows(RuntimeException::class.java) {
            AirPlayNative.start("x".toByteArray(), 0, ByteArray(5), ByteArray(0), 1280, 720, 30, 40, false)
        }
        assertTrue(bad.message.orEmpty().contains("BAD_INPUT"), bad.message)
        assertThrows(RuntimeException::class.java) {
            AirPlayNative.nextFrame(h, ByteBuffer.allocate(16), meta, 0) // not direct
        }
        AirPlayNative.stop(h)
        val gone = assertThrows(RuntimeException::class.java) { AirPlayNative.port(h) }
        assertTrue(gone.message.orEmpty().contains("UNKNOWN_HANDLE"), gone.message)
    }
}
