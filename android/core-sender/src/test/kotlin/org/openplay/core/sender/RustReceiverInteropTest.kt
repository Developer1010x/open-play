package org.openplay.core.sender

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertInstanceOf
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.crypto.Pairing
import org.openplay.core.protocol.SessionEndReason
import org.openplay.core.protocol.SignalingMessage
import java.io.File
import java.io.IOException
import java.net.ServerSocket
import java.nio.file.Files
import java.nio.file.Path
import java.util.Collections
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * The Kotlin sender against the **real Rust receiver**:
 * `crates/apps/openplay-receiver/examples/receiver_probe.rs` runs
 * `openplay_receiver::start` (the TLS signaling server and the gate of the
 * `openplay-receiver` binary) with the probe pressing Allow, and the sender side
 * is [ShareSender] and [SenderHandshake] with [JniSenderPairing] over the real
 * `pairing.rs`. The reverse of `scripts/android-pairing-interop`.
 *
 * Skipped unless `-Popenplay.jniLib` and `-Popenplay.rustReceiver` are both set;
 * `scripts/android-share-interop` builds both and runs this class. The code goes
 * from the probe to the test through a 0600 file in the test's own directory and
 * is never printed.
 */
class RustReceiverInteropTest {
    private val jniLib = System.getProperty("openplay.jniLib").orEmpty()
    private val probePath = System.getProperty("openplay.rustReceiver").orEmpty()

    @TempDir
    lateinit var dir: Path

    private val probes = mutableListOf<Probe>()
    private val pairing = JniSenderPairing()

    @BeforeEach
    fun setUp() {
        assumeTrue(jniLib.isNotEmpty() && probePath.isNotEmpty(), "set -Popenplay.jniLib and -Popenplay.rustReceiver")
        Pairing.load(File(jniLib).absoluteFile)
    }

    @AfterEach
    fun tearDown() {
        probes.forEach { it.stop() }
    }

    /** One receiver_probe process with its own data directory (so its own certificate) and port. */
    inner class Probe(vararg flags: String) {
        val port = ServerSocket(0).use { it.localPort }
        val home: Path = Files.createTempDirectory(dir, "rx")
        val codeFile: Path = home.resolve("code")
        val lines = LinkedBlockingQueue<String>()
        val all: MutableList<String> = Collections.synchronizedList(mutableListOf())
        private val process: Process = ProcessBuilder(
            listOf(File(probePath).absolutePath, "--port", "$port", "--seconds", "40", "--code-file", codeFile.toString()) + flags,
        ).apply {
            environment()["HOME"] = home.toString()
            environment()["XDG_DATA_HOME"] = home.resolve("data").toString()
            environment()["XDG_CONFIG_HOME"] = home.resolve("config").toString()
            environment()["RUST_LOG"] = "warn"
            redirectErrorStream(true)
        }.start()
        val fingerprint: String

        init {
            probes += this
            Thread {
                process.inputStream.bufferedReader().forEachLine {
                    all += it
                    lines.put(it)
                }
            }.apply { isDaemon = true }.start()
            fingerprint = expect("FINGERPRINT").removePrefix("FINGERPRINT ")
            expect("LISTENING")
        }

        /** Waits for a line starting with [prefix], skipping others. */
        fun expect(prefix: String, seconds: Long = 20): String {
            val end = System.nanoTime() + seconds * 1_000_000_000
            while (System.nanoTime() < end) {
                val line = lines.poll(200, TimeUnit.MILLISECONDS) ?: continue
                if (line.startsWith(prefix)) return line
            }
            throw AssertionError("the receiver probe never said $prefix; it said: ${all.filter { it.matches(Regex("^[A-Z_]+( .*)?$")) }}")
        }

        fun said(prefix: String) = all.any { it.startsWith(prefix) }

        fun count(prefix: String) = all.count { it.startsWith(prefix) }

        fun discovered() = ReceiverTarget.Discovered.fromAdvert("probe", "probe", fingerprint, listOf("127.0.0.1"), port)!!

        fun manual() = ReceiverTarget.Manual(HostPort("127.0.0.1", port))

        fun stop() {
            process.destroy()
            if (!process.waitFor(5, TimeUnit.SECONDS)) process.destroyForcibly()
        }
    }

    /** Types the code the probe's receiver shows, as the person at the phone would, optionally spoiled. */
    private inner class TypesCode(private val probe: Probe, private val spoil: Boolean = false) : ShareControl {
        @Volatile var asked = 0

        override fun isStopped() = false

        override fun requestCode() {
            asked++
        }

        override fun takeCode(): String? {
            if (asked == 0 || !Files.exists(probe.codeFile)) return null
            val code = Files.readString(probe.codeFile).trim()
            Files.delete(probe.codeFile)
            if (!spoil) return code
            return code.map { if (it == '9') '0' else it + 1 }.joinToString("")
        }
    }

    private fun sender(store: RememberedReceivers? = null) = ShareSender(pairing, "openplay-kotlin-interop", store)

    private val offer = ShareOffer("Android share test")

    private fun end(result: OpenResult) {
        val open = result as OpenResult.Open
        open.connection.send(SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED))
        open.connection.close()
    }

    @Test
    fun `a discovered receiver, pinned, lets the phone in after Allow and the code, and proves itself`() {
        val probe = Probe()
        val control = TypesCode(probe)
        val result = sender().open(probe.discovered(), offer, control)
        assertInstanceOf(OpenResult.Open::class.java, result, "$result")
        val open = result as OpenResult.Open
        assertEquals("h264", open.accepted.negotiated.videoCodec)
        assertEquals(probe.fingerprint, open.connection.fingerprint)
        assertEquals(1, control.asked)
        assertTrue(probe.said("PENDING") && probe.said("ALLOWED") && probe.said("CODE_SHOWN"))
        end(result)
    }

    @Test
    fun `a receiver added by address connects unpinned and the code binds the certificate it saw`() {
        val probe = Probe()
        val result = sender().open(probe.manual(), offer, TypesCode(probe))
        assertInstanceOf(OpenResult.Open::class.java, result, "$result")
        assertEquals(probe.fingerprint, (result as OpenResult.Open).connection.fingerprint)
        end(result)
    }

    @Test
    fun `a pin that does not match never reaches the receiver's prompt`() {
        val probe = Probe()
        val other = Probe()
        val wrong = ReceiverTarget.Discovered.fromAdvert("probe", "probe", other.fingerprint, listOf("127.0.0.1"), probe.port)!!
        assertThrows(IOException::class.java) { sender().open(wrong, offer, TypesCode(probe)) }
        Thread.sleep(500)
        assertFalse(probe.said("PENDING"), "no prompt for a connection that failed the pin")
    }

    @Test
    fun `Decline at the receiver is a refusal that is not retried`() {
        val probe = Probe("--deny")
        val e = assertThrows(ShareRefused::class.java) { sender().open(probe.discovered(), offer, TypesCode(probe)) }
        assertEquals("The person at the receiver declined", e.message)
        assertFalse(probe.said("CODE_SHOWN"))
    }

    @Test
    fun `a wrong code is refused and nothing is accepted`() {
        val probe = Probe()
        val store = MemoryReceivers()
        val e = assertThrows(ShareRefused::class.java) { sender(store).open(probe.discovered(), offer, TypesCode(probe, spoil = true)) }
        assertEquals("Wrong code. Share again to get a new one", e.message)
        assertTrue(store.map.isEmpty())
    }

    @Test
    fun `a remembered receiver needs no code the second time, and Allow is still asked`() {
        val probe = Probe("--remember")
        val store = MemoryReceivers()
        val first = TypesCode(probe)
        end(sender(store).open(probe.discovered(), offer, first))
        assertEquals(1, first.asked)
        assertTrue(store.secret(probe.fingerprint) != null, "the receiver is remembered after its proof")
        probe.expect("ALLOWED")
        Thread.sleep(500) // the first session's teardown

        val second = TypesCode(probe)
        val again = sender(store).open(probe.discovered(), offer, second)
        assertInstanceOf(OpenResult.Open::class.java, again, "$again")
        assertEquals(0, second.asked, "no code the second time")
        probe.expect("ALLOWED")
        assertEquals(2, probe.count("PENDING"), "Allow was asked both times")
        assertEquals(1, probe.count("CODE_SHOWN"))
        end(again)
    }
}
