package org.openplay.core.net

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import java.io.File

/**
 * The defaults of [SignalingLimits] are read out of the Rust sources, so a
 * change on either side fails here until the other follows.
 */
class SignalingLimitsTest {
    private val repo = File(System.getProperty("openplay.repo") ?: error("openplay.repo is not set; run through Gradle"))
    private val serverRs = File(repo, "crates/net/openplay-signaling/src/server.rs").readText()
    private val libRs = File(repo, "crates/net/openplay-signaling/src/lib.rs").readText()

    /** `const NAME: Duration = Duration::from_secs(N)` or `from_millis(N)`, in milliseconds. */
    private fun durationMs(name: String): Long {
        val m = Regex("""const $name: Duration = Duration::from_(secs|millis)\((\d+)\);""").find(serverRs)
            ?: error("no Duration const $name in server.rs")
        val n = m.groupValues[2].toLong()
        return if (m.groupValues[1] == "secs") n * 1000 else n
    }

    private fun number(name: String, source: String = serverRs): Long {
        val m = Regex("""const $name: \w+ = ([\d *_]+);""").find(source) ?: error("no const $name")
        return m.groupValues[1].replace("_", "").split('*').map { it.trim().toLong() }.reduce(Long::times)
    }

    @Test
    fun `the defaults are the values in server rs and lib rs`() {
        val d = SignalingLimits()
        assertEquals(durationMs("HANDSHAKE_TIMEOUT"), d.handshakeTimeoutMs)
        assertEquals(durationMs("IDLE_TIMEOUT"), d.idleTimeoutMs)
        assertEquals(durationMs("KEEPALIVE_INTERVAL"), d.keepaliveIntervalMs)
        assertEquals(durationMs("HELLO_DEADLINE"), d.helloDeadlineMs)
        assertEquals(durationMs("CLOSE_TIMEOUT"), d.closeTimeoutMs)
        assertEquals(durationMs("ACCEPT_BACKOFF"), d.acceptBackoffMs)
        assertEquals(number("MAX_CONNECTIONS"), d.maxConnections.toLong())
        assertEquals(number("MAX_CONNECTIONS_PER_IP"), d.maxConnectionsPerIp.toLong())
        assertEquals(number("MAX_FED_CONNECTIONS"), d.maxFedConnections.toLong())
        assertEquals(number("MAX_MESSAGES_PER_SECOND"), d.maxMessagesPerSecond.toLong())
        assertEquals(number("LISTEN_BACKLOG"), d.listenBacklog.toLong())
        assertEquals(number("MAX_MESSAGE_BYTES", libRs), d.maxMessageBytes.toLong())
        val replyQueue = Regex("""mpsc::channel::<SignalingMessage>\((\d+)\)""").find(serverRs)?.groupValues?.get(1)?.toInt()
        assertEquals(replyQueue, d.replyQueue)
    }
}
