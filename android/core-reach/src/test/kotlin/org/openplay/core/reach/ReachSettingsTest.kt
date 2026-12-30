package org.openplay.core.reach

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Test

/** The typed relay and STUN server: the cases of `stun_uri`'s tests, and nothing printed. */
class ReachSettingsTest {
    @Test
    fun `a STUN server is read as the computer reads it, in libwebrtc's form`() {
        for (empty in listOf("", "  ")) assertNull(StunServer.parse(empty))
        for (typed in listOf("stun://stun.example.org:3478", "stun:stun.example.org", "stun.example.org", " stun.example.org:3478 ")) {
            assertEquals("stun:stun.example.org:3478", StunServer.parse(typed), typed)
        }
        assertEquals("stun:192.0.2.1:19302", StunServer.parse("192.0.2.1:19302"))
        for (bad in listOf(
            "turn:stun.example.org", "stun://", "stun.example.org:", "stun.example.org:0", "stun.example.org:65536",
            "stun.example.org:+1", "stun://user@host", "stun://[::1]:3478", "-host", "host/path", "host?transport=tcp", "a b",
        )) {
            val e = assertThrows(IllegalArgumentException::class.java, { StunServer.parse(bad) }, bad)
            assertEquals(StunServer.INVALID, e.message)
        }
    }

    @Test
    fun `a relay address is needed, and STUN is none unless typed`() {
        val e = assertThrows(IllegalArgumentException::class.java) { ReachSettings.parse("  ", "stun.example.org") }
        assertEquals(ReachTarget.NO_RELAY, e.message)
        assertNull(ReachSettings.parse("relay.example.org", "").stun)
        assertNull(ReachTarget.typed("relay.example.org", "0000-0000-000").stun)
        assertEquals("stun:s.example.org:3478", ReachTarget.typed("relay.example.org", "0000-0000-000", "s.example.org").stun)
    }

    @Test
    fun `no ID, relay or STUN address is printed`() {
        val shown = listOf(
            ReachSettings.parse("relay.example.org:8443", "stun.example.org"),
            ReachTarget.typed("relay.example.org:8443", "01ab01cd01h", "stun.example.org"),
            RelayAddress.parse("relay.example.org:8443"),
            ReachView.Ready(ReachId.of("01ab01cd01h"), 1),
        ).joinToString()
        for (secret in listOf("relay.example", "8443", "stun.example", "01AB")) {
            assertEquals(false, shown.contains(secret), "$secret in $shown")
        }
    }
}
