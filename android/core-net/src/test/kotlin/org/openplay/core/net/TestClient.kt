package org.openplay.core.net

import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.net.InetAddress
import java.net.Socket
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.Base64
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager

/**
 * A minimal WebSocket client over TLS that accepts only the certificate with
 * [pin] as its fingerprint, as `client_config_pinned` does. Frames are written
 * by hand so the tests can send what no good client would.
 */
internal class TestClient(
    port: Int,
    pin: String,
    timeoutMs: Int = 5_000,
    upgrade: Boolean = true,
    /** A small SO_RCVBUF, for a client that stops reading and should fill the server's buffers fast. */
    receiveBuffer: Int? = null,
    /** Only these cipher suites, to check what the server refuses. */
    cipherSuites: Array<String>? = null,
) : AutoCloseable {
    val socket: SSLSocket
    private val output: OutputStream
    private val input: BufferedInputStream
    private val reader: WebSocket.Reader
    private val random = SecureRandom()

    init {
        val trust = object : X509TrustManager {
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                if (Fingerprint.normalise(Fingerprint.of(chain[0].encoded)) != Fingerprint.normalise(pin)) {
                    throw CertificateException("certificate is not the pinned one")
                }
            }

            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = throw CertificateException()

            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        val ctx = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
        val plain = Socket()
        receiveBuffer?.let { plain.receiveBufferSize = it }
        plain.connect(java.net.InetSocketAddress(InetAddress.getLoopbackAddress(), port), timeoutMs)
        socket = ctx.socketFactory.createSocket(plain, "receiver.invalid", port, true) as SSLSocket
        cipherSuites?.let {
            socket.enabledProtocols = arrayOf("TLSv1.2")
            socket.enabledCipherSuites = it
        }
        socket.soTimeout = timeoutMs
        socket.startHandshake()
        output = socket.outputStream
        input = BufferedInputStream(socket.inputStream)
        reader = WebSocket.Reader(input, 1 shl 20, masked = false)
        if (upgrade) upgrade()
    }

    private fun upgrade() {
        val key = Base64.getEncoder().encodeToString(ByteArray(16).also(random::nextBytes))
        output.write(
            ("GET / HTTP/1.1\r\nHost: receiver.invalid\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
                "Sec-WebSocket-Key: $key\r\nSec-WebSocket-Version: 13\r\n\r\n").toByteArray(),
        )
        output.flush()
        val head = ByteArrayOutputStream()
        while (!head.toString().endsWith("\r\n\r\n")) {
            val b = input.read()
            if (b < 0) throw IOException("closed during upgrade")
            head.write(b)
        }
        check(head.toString().startsWith("HTTP/1.1 101 ")) { "upgrade refused: $head" }
    }

    fun sendText(text: String) = send(WebSocket.OP_TEXT, text.toByteArray())

    fun send(opcode: Int, payload: ByteArray, fin: Boolean = true) {
        if (fin) {
            WebSocket.writeFrame(output, opcode, payload, ByteArray(4).also(random::nextBytes))
        } else {
            // A first fragment: FIN clear. Only used for short test payloads.
            val mask = ByteArray(4).also(random::nextBytes)
            val head = ByteArrayOutputStream()
            head.write(opcode)
            when {
                payload.size < 126 -> head.write(0x80 or payload.size)
                else -> {
                    head.write(0x80 or 126)
                    head.write(payload.size shr 8)
                    head.write(payload.size and 0xFF)
                }
            }
            head.write(mask)
            head.write(ByteArray(payload.size) { (payload[it].toInt() xor mask[it and 3].toInt()).toByte() })
            output.write(head.toByteArray())
            output.flush()
        }
    }

    fun sendRaw(bytes: ByteArray) {
        output.write(bytes)
        output.flush()
    }

    /** The next message or control frame; null at the end of the stream. */
    fun next(): WebSocket.Message? = reader.next()

    /** Skips pings, returns the next other frame. */
    fun nextNotPing(): WebSocket.Message? {
        while (true) {
            val m = next() ?: return null
            if (m.opcode != WebSocket.OP_PING) return m
        }
    }

    /** True when the server closed: a close frame, then the end of the stream (or a reset). */
    fun closedByServer(): Int? {
        var code: Int? = null
        try {
            while (true) {
                val m = next() ?: return code ?: -1
                if (m.opcode == WebSocket.OP_CLOSE) {
                    code = if (m.payload.size >= 2) ((m.payload[0].toInt() and 0xFF) shl 8) or (m.payload[1].toInt() and 0xFF) else 0
                }
            }
        } catch (e: java.net.SocketTimeoutException) {
            return null
        } catch (e: IOException) {
            return code ?: -1
        }
    }

    override fun close() {
        try {
            socket.close()
        } catch (_: IOException) {
        }
    }
}

/** A plain TCP socket, for peers that never finish TLS. */
fun rawSocket(port: Int, timeoutMs: Int = 5_000): Socket =
    Socket(InetAddress.getLoopbackAddress(), port).apply { soTimeout = timeoutMs }
