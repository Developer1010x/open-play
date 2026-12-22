package org.openplay.core.reach

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/**
 * A scripted relay on loopback for unit tests of the client: it accepts one
 * WebSocket upgrade and then runs [script] with the client's request path and
 * the raw streams. Frames from the server are unmasked, as a real one sends them.
 */
class FakeRelay(private val script: FakeRelay.Peer.() -> Unit) : AutoCloseable {
    private val server = ServerSocket(0, 4, InetAddress.getLoopbackAddress())
    val address: RelayAddress = RelayAddress.parse("ws://127.0.0.1:${server.localPort}")
    val failures = LinkedBlockingQueue<Throwable>()

    class Peer(val path: String, val socket: Socket, val input: InputStream, val output: OutputStream) {
        fun text(text: String) = frame(0x1, text.toByteArray())

        fun frame(opcode: Int, payload: ByteArray, fin: Boolean = true) {
            val head = ByteArrayOutputStream()
            head.write((if (fin) 0x80 else 0) or opcode)
            when {
                payload.size < 126 -> head.write(payload.size)
                else -> {
                    head.write(126)
                    head.write(payload.size shr 8)
                    head.write(payload.size and 0xFF)
                }
            }
            output.write(head.toByteArray())
            output.write(payload)
            output.flush()
        }

        /** Reads one masked client frame: opcode and unmasked payload. */
        fun read(): Pair<Int, ByteArray> {
            val b0 = input.read()
            val b1 = input.read()
            check(b1 and 0x80 != 0) { "client frame not masked" }
            var len = b1 and 0x7F
            if (len == 126) len = (input.read() shl 8) or input.read()
            check(len < 0x10000) { "test frames are small" }
            val mask = input.readNBytes(4)
            val payload = input.readNBytes(len)
            for (i in payload.indices) payload[i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()
            return (b0 and 0x0F) to payload
        }
    }

    init {
        thread(isDaemon = true, name = "fake-relay") {
            try {
                server.accept().use { socket ->
                    val input = socket.getInputStream()
                    val head = StringBuilder()
                    while (!head.endsWith("\r\n\r\n")) head.append(input.read().toChar())
                    val lines = head.lines()
                    val path = lines.first().split(' ')[1]
                    val key = lines.first { it.lowercase().startsWith("sec-websocket-key:") }.substringAfter(':').trim()
                    val accept = Base64.getEncoder().encodeToString(
                        MessageDigest.getInstance("SHA-1").digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray()),
                    )
                    val output = socket.getOutputStream()
                    output.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: $accept\r\n\r\n".toByteArray())
                    output.flush()
                    Peer(path, socket, input, output).script()
                }
            } catch (t: Throwable) {
                failures += t
            }
        }
    }

    override fun close() = server.close()

    fun client() = ReachClient(address)

    fun noFailures() {
        failures.poll(100, TimeUnit.MILLISECONDS)?.let { throw AssertionError("the fake relay failed", it) }
    }
}
