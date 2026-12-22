package org.openplay.core.net

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.security.MessageDigest
import java.util.Base64

/**
 * The parts of RFC 6455 a signaling server needs: the opening handshake, and
 * frames in both directions. No extensions are negotiated, so every RSV bit
 * must be zero. Text is checked to be UTF-8. Limits are enforced while reading:
 * a frame or a reassembled message longer than `maxMessageBytes` is refused
 * before its payload is read (tungstenite's `max_frame_size` and
 * `max_message_size`, both 64 KiB in `openplay-signaling`).
 */
internal object WebSocket {
    const val OP_CONTINUATION = 0x0
    const val OP_TEXT = 0x1
    const val OP_BINARY = 0x2
    const val OP_CLOSE = 0x8
    const val OP_PING = 0x9
    const val OP_PONG = 0xA

    const val CLOSE_NORMAL = 1000
    const val CLOSE_PROTOCOL_ERROR = 1002
    const val CLOSE_INVALID_DATA = 1007
    const val CLOSE_TOO_BIG = 1009

    /** The longest request head we read. Senders send a few hundred bytes. */
    const val MAX_REQUEST_HEAD_BYTES = 8 * 1024

    private const val GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

    /** The peer broke the protocol; close with [code]. */
    class ProtocolException(val code: Int, message: String) : IOException(message)

    /** One complete message, or one control frame. */
    class Message(val opcode: Int, val payload: ByteArray) {
        fun text(): String = try {
            Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(payload))
                .toString()
        } catch (e: CharacterCodingException) {
            throw ProtocolException(CLOSE_INVALID_DATA, "text message is not UTF-8")
        }
    }

    /**
     * Reads the client's upgrade request and answers it. Returns false (after a
     * `400`) for anything that is not a WebSocket version 13 upgrade.
     */
    fun acceptUpgrade(input: InputStream, output: OutputStream): Boolean {
        val head = readRequestHead(input)
        val lines = head.split("\r\n")
        val requestLine = lines.first().split(' ')
        val headers = HashMap<String, String>()
        for (line in lines.drop(1)) {
            if (line.isEmpty()) continue
            val colon = line.indexOf(':')
            if (colon <= 0) return badRequest(output)
            val name = line.substring(0, colon).trim().lowercase()
            val value = line.substring(colon + 1).trim()
            // A repeated header is folded with a comma, as HTTP allows.
            headers[name] = headers[name]?.let { "$it, $value" } ?: value
        }
        val key = headers["sec-websocket-key"]
        val ok = requestLine.size == 3 && requestLine[0] == "GET" && requestLine[2] == "HTTP/1.1" &&
            tokens(headers["upgrade"]).contains("websocket") &&
            tokens(headers["connection"]).contains("upgrade") &&
            headers["sec-websocket-version"] == "13" &&
            key != null && decodesTo16Bytes(key)
        if (!ok) return badRequest(output)
        val accept = Base64.getEncoder().encodeToString(
            MessageDigest.getInstance("SHA-1").digest((key + GUID).toByteArray(Charsets.US_ASCII)),
        )
        output.write(
            ("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
                "Sec-WebSocket-Accept: $accept\r\n\r\n").toByteArray(Charsets.US_ASCII),
        )
        output.flush()
        return true
    }

    private fun tokens(value: String?): List<String> = value.orEmpty().split(',').map { it.trim().lowercase() }

    private fun decodesTo16Bytes(key: String): Boolean =
        try {
            Base64.getDecoder().decode(key).size == 16
        } catch (_: IllegalArgumentException) {
            false
        }

    private fun badRequest(output: OutputStream): Boolean {
        output.write("HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".toByteArray(Charsets.US_ASCII))
        output.flush()
        return false
    }

    private fun readRequestHead(input: InputStream): String {
        val bytes = ByteArrayOutputStream()
        var tail = 0
        while (true) {
            val b = input.read()
            if (b < 0) throw IOException("connection closed during the upgrade request")
            bytes.write(b)
            if (bytes.size() > MAX_REQUEST_HEAD_BYTES) throw IOException("upgrade request longer than $MAX_REQUEST_HEAD_BYTES bytes")
            // Count the bytes of "\r\n\r\n" seen in a row.
            tail = when {
                b == '\r'.code && (tail == 0 || tail == 2) -> tail + 1
                b == '\n'.code && (tail == 1 || tail == 3) -> tail + 1
                b == '\r'.code -> 1
                else -> 0
            }
            if (tail == 4) return String(bytes.toByteArray(), 0, bytes.size() - 4, Charsets.ISO_8859_1)
        }
    }

    /**
     * Reads frames until one whole message or one control frame is in. Control
     * frames between fragments are returned as they come; [Reader] keeps the
     * partial message for the next call.
     */
    class Reader(private val input: InputStream, private val maxMessageBytes: Int, private val masked: Boolean = true) {
        private var partial: ByteArrayOutputStream? = null
        private var partialOpcode = 0

        fun next(): Message? {
            while (true) {
                val b0 = input.read()
                if (b0 < 0) return null
                val b1 = readByte()
                val fin = b0 and 0x80 != 0
                val opcode = b0 and 0x0F
                if (b0 and 0x70 != 0) throw ProtocolException(CLOSE_PROTOCOL_ERROR, "RSV bits set without an extension")
                val isMasked = b1 and 0x80 != 0
                if (isMasked != masked) {
                    throw ProtocolException(CLOSE_PROTOCOL_ERROR, if (masked) "client frame not masked" else "server frame masked")
                }
                val length: Long = when (val len7 = b1 and 0x7F) {
                    126 -> (readByte().toLong() shl 8) or readByte().toLong()
                    127 -> {
                        var n = 0L
                        repeat(8) { n = (n shl 8) or readByte().toLong() }
                        if (n < 0) throw ProtocolException(CLOSE_PROTOCOL_ERROR, "frame length has its top bit set")
                        n
                    }
                    else -> len7.toLong()
                }
                val control = opcode >= 0x8
                if (control) {
                    if (opcode !in setOf(OP_CLOSE, OP_PING, OP_PONG)) throw ProtocolException(CLOSE_PROTOCOL_ERROR, "unknown opcode $opcode")
                    if (!fin || length > 125) throw ProtocolException(CLOSE_PROTOCOL_ERROR, "control frame fragmented or over 125 bytes")
                } else if (opcode !in setOf(OP_CONTINUATION, OP_TEXT, OP_BINARY)) {
                    throw ProtocolException(CLOSE_PROTOCOL_ERROR, "unknown opcode $opcode")
                }
                // Refused on the header alone, so a peer cannot make us allocate.
                val sofar = partial?.size() ?: 0
                if (length > maxMessageBytes || (!control && sofar + length > maxMessageBytes)) {
                    throw ProtocolException(CLOSE_TOO_BIG, "frame or message over $maxMessageBytes bytes")
                }
                val mask = if (isMasked) ByteArray(4).also { readFully(it) } else null
                val payload = ByteArray(length.toInt()).also { readFully(it) }
                if (mask != null) for (i in payload.indices) payload[i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()

                if (control) return Message(opcode, payload)
                when {
                    opcode == OP_CONTINUATION && partial == null ->
                        throw ProtocolException(CLOSE_PROTOCOL_ERROR, "continuation frame with no message started")
                    opcode != OP_CONTINUATION && partial != null ->
                        throw ProtocolException(CLOSE_PROTOCOL_ERROR, "new message before the last one ended")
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

    /** Writes one unfragmented frame and flushes. Server frames are unmasked; a client must pass a [mask]. */
    fun writeFrame(output: OutputStream, opcode: Int, payload: ByteArray, mask: ByteArray? = null) {
        val head = ByteArrayOutputStream()
        head.write(0x80 or opcode)
        val maskBit = if (mask != null) 0x80 else 0
        when {
            payload.size < 126 -> head.write(maskBit or payload.size)
            payload.size <= 0xFFFF -> {
                head.write(maskBit or 126)
                head.write(payload.size shr 8)
                head.write(payload.size and 0xFF)
            }
            else -> {
                head.write(maskBit or 127)
                for (shift in 56 downTo 0 step 8) head.write((payload.size.toLong() shr shift).toInt() and 0xFF)
            }
        }
        val body = if (mask != null) {
            head.write(mask)
            ByteArray(payload.size) { (payload[it].toInt() xor mask[it and 3].toInt()).toByte() }
        } else {
            payload
        }
        output.write(head.toByteArray())
        output.write(body)
        output.flush()
    }

    fun closePayload(code: Int): ByteArray = byteArrayOf((code shr 8).toByte(), code.toByte())
}
