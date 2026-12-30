package org.openplay.core.reach

import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

/**
 * The client half of RFC 6455 over any pair of streams: the opening handshake,
 * masked frames out, unmasked frames in. No extensions, so every RSV bit must be
 * zero. A frame or a reassembled message over [maxMessageBytes] is refused on its
 * header, before the payload is read (tungstenite's limits, `web_socket_config`
 * in `message.rs`). Used for the relay connection, and by the tests for the
 * signaling connection inside the pipe.
 */
internal class ClientWebSocket private constructor(
    /** Closed to end the connection; may be null when only streams are given (tests). */
    private val socket: Socket?,
    input: InputStream,
    private val output: OutputStream,
    private val maxMessageBytes: Int,
    private val random: SecureRandom,
    /** The TCP socket under [socket] (under TLS); what [abort] closes. */
    private val raw: Socket? = socket,
) : Closeable {
    private val input = if (input is BufferedInputStream) input else BufferedInputStream(input)
    private val writeLock = Any()
    private var partial: ByteArrayOutputStream? = null
    private var partialOpcode = 0

    @Volatile
    private var closeSent = false

    /** One whole message, or one control frame. */
    class Message(val opcode: Int, val payload: ByteArray) {
        fun text(): String = try {
            Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(payload))
                .toString()
        } catch (_: CharacterCodingException) {
            throw IOException("text message is not UTF-8")
        }
    }

    companion object {
        const val OP_CONTINUATION = 0x0
        const val OP_TEXT = 0x1
        const val OP_BINARY = 0x2
        const val OP_CLOSE = 0x8
        const val OP_PING = 0x9
        const val OP_PONG = 0xA

        /** The longest response head we read. A relay sends a few hundred bytes. */
        const val MAX_RESPONSE_HEAD_BYTES = 8 * 1024

        private const val GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

        /**
         * Sends the upgrade request for [path] with `Host: [host]`, and checks the
         * answer is a `101` with the right `Sec-WebSocket-Accept`.
         */
        fun open(
            socket: Socket?,
            input: InputStream,
            output: OutputStream,
            host: String,
            path: String,
            maxMessageBytes: Int,
            random: SecureRandom = SecureRandom(),
            raw: Socket? = socket,
        ): ClientWebSocket {
            val key = Base64.getEncoder().encodeToString(ByteArray(16).also(random::nextBytes))
            output.write(
                ("GET $path HTTP/1.1\r\nHost: $host\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
                    "Sec-WebSocket-Key: $key\r\nSec-WebSocket-Version: 13\r\n\r\n").toByteArray(Charsets.US_ASCII),
            )
            output.flush()
            val buffered = BufferedInputStream(input)
            val lines = readHead(buffered).split("\r\n")
            val status = lines.first().split(' ')
            if (status.size < 2 || status[0] != "HTTP/1.1" || status[1] != "101") {
                throw IOException("the server did not switch to WebSocket")
            }
            val headers = HashMap<String, String>()
            for (line in lines.drop(1)) {
                val colon = line.indexOf(':')
                if (colon <= 0) throw IOException("bad header in the WebSocket answer")
                val name = line.substring(0, colon).trim().lowercase()
                val value = line.substring(colon + 1).trim()
                headers[name] = headers[name]?.let { "$it, $value" } ?: value
            }
            val expected = Base64.getEncoder().encodeToString(
                MessageDigest.getInstance("SHA-1").digest((key + GUID).toByteArray(Charsets.US_ASCII)),
            )
            val ok = tokens(headers["upgrade"]).contains("websocket") &&
                tokens(headers["connection"]).contains("upgrade") &&
                headers["sec-websocket-accept"] == expected &&
                headers["sec-websocket-extensions"] == null
            if (!ok) throw IOException("the WebSocket answer is not valid")
            return ClientWebSocket(socket, buffered, output, maxMessageBytes, random, raw)
        }

        private fun tokens(value: String?): List<String> = value.orEmpty().split(',').map { it.trim().lowercase() }

        private fun readHead(input: InputStream): String {
            val bytes = ByteArrayOutputStream()
            var tail = 0
            while (true) {
                val b = input.read()
                if (b < 0) throw IOException("connection closed during the WebSocket answer")
                bytes.write(b)
                if (bytes.size() > MAX_RESPONSE_HEAD_BYTES) throw IOException("WebSocket answer too long")
                tail = when {
                    b == '\r'.code && (tail == 0 || tail == 2) -> tail + 1
                    b == '\n'.code && (tail == 1 || tail == 3) -> tail + 1
                    b == '\r'.code -> 1
                    else -> 0
                }
                if (tail == 4) return String(bytes.toByteArray(), 0, bytes.size() - 4, Charsets.ISO_8859_1)
            }
        }
    }

    /**
     * The next whole message or control frame; null when the stream ended. A ping
     * is answered here, and returned too, so that a caller can count it as life.
     */
    fun next(): Message? {
        while (true) {
            val b0 = input.read()
            if (b0 < 0) return null
            val b1 = readByte()
            val fin = b0 and 0x80 != 0
            val opcode = b0 and 0x0F
            if (b0 and 0x70 != 0) throw IOException("RSV bits set without an extension")
            if (b1 and 0x80 != 0) throw IOException("server frame masked")
            val length: Long = when (val len7 = b1 and 0x7F) {
                126 -> (readByte().toLong() shl 8) or readByte().toLong()
                127 -> {
                    var n = 0L
                    repeat(8) { n = (n shl 8) or readByte().toLong() }
                    if (n < 0) throw IOException("frame length has its top bit set")
                    n
                }
                else -> len7.toLong()
            }
            val control = opcode >= 0x8
            if (control) {
                if (opcode !in setOf(OP_CLOSE, OP_PING, OP_PONG)) throw IOException("unknown opcode")
                if (!fin || length > 125) throw IOException("control frame fragmented or over 125 bytes")
            } else if (opcode !in setOf(OP_CONTINUATION, OP_TEXT, OP_BINARY)) {
                throw IOException("unknown opcode")
            }
            val sofar = partial?.size() ?: 0
            if (length > maxMessageBytes || (!control && sofar + length > maxMessageBytes)) {
                throw IOException("frame or message over $maxMessageBytes bytes")
            }
            val payload = ByteArray(length.toInt()).also { readFully(it) }
            if (control) {
                if (opcode == OP_PING) send(OP_PONG, payload)
                return Message(opcode, payload)
            }
            when {
                opcode == OP_CONTINUATION && partial == null -> throw IOException("continuation frame with no message started")
                opcode != OP_CONTINUATION && partial != null -> throw IOException("new message before the last one ended")
            }
            if (fin && partial == null) return Message(opcode, payload)
            val buffer = partial ?: ByteArrayOutputStream().also { partial = it; partialOpcode = opcode }
            buffer.write(payload)
            if (fin) {
                partial = null
                return Message(partialOpcode, buffer.toByteArray())
            }
        }
    }

    /** Writes one masked, unfragmented frame and flushes. Safe from several threads. */
    fun send(opcode: Int, payload: ByteArray, offset: Int = 0, length: Int = payload.size) {
        synchronized(writeLock) {
            if (closeSent) throw IOException("the connection is closing")
            if (opcode == OP_CLOSE) closeSent = true
            val mask = ByteArray(4).also(random::nextBytes)
            val head = ByteArrayOutputStream(14)
            head.write(0x80 or opcode)
            when {
                length < 126 -> head.write(0x80 or length)
                length <= 0xFFFF -> {
                    head.write(0x80 or 126)
                    head.write(length shr 8)
                    head.write(length and 0xFF)
                }
                else -> {
                    head.write(0x80 or 127)
                    for (shift in 56 downTo 0 step 8) head.write((length.toLong() shr shift).toInt() and 0xFF)
                }
            }
            head.write(mask)
            val body = ByteArray(length) { (payload[offset + it].toInt() xor mask[it and 3].toInt()).toByte() }
            output.write(head.toByteArray())
            output.write(body)
            output.flush()
        }
    }

    fun sendText(text: String) = send(OP_TEXT, text.toByteArray(Charsets.UTF_8))

    /** A read timeout on the socket, 0 for none: how long a peer may be silent. */
    fun setSilenceLimit(ms: Int) {
        socket?.soTimeout = ms
    }

    /** Says goodbye if it can, then closes the socket. */
    override fun close() {
        try {
            if (!closeSent) send(OP_CLOSE, byteArrayOf(0x03, 0xE8.toByte())) // 1000, normal
        } catch (_: IOException) {
            // Already broken: closing the socket below is all that is left.
        }
        socket?.close() ?: output.close()
    }

    /**
     * Closes the TCP socket at once, with no goodbye. For deadlines: never waits
     * on a write lock, neither this class's nor TLS's, which closing the
     * `SSLSocket` takes and a writer stuck on a silent peer holds.
     */
    fun abort() {
        try {
            raw?.close() ?: output.close()
        } catch (_: IOException) {
        }
    }

    private fun readByte(): Int {
        val b = input.read()
        if (b < 0) throw IOException("connection closed inside a frame")
        return b
    }

    private fun readFully(into: ByteArray) {
        var off = 0
        while (off < into.size) {
            val n = input.read(into, off, into.size - off)
            if (n < 0) throw IOException("connection closed inside a frame")
            off += n
        }
    }
}
