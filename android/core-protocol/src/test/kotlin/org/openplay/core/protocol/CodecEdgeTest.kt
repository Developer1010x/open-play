package org.openplay.core.protocol

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows

/**
 * Inputs not in fixtures/protocol yet. Each expectation was taken from the real
 * `SignalingMessage` (message.rs compiled unmodified with serde_json 1.0.157,
 * the version in Cargo.lock) on 2026-12-22. They belong in
 * crates/core/openplay-protocol/tests/fixtures.rs; until they are there, they
 * live here.
 */
class CodecEdgeTest {
    @Test
    fun `strings are escaped exactly as serde_json escapes them`() {
        val sdp = "\u0000\u001f\u007f\b\u000c\n\r\t\"\\/\u00e9\uD83D\uDE00\u2028\u2029\u0085<>&'"
        val expected = byteArrayOf(
            123, 34, 116, 121, 112, 101, 34, 58, 34, 115, 100, 112, 95, 111, 102, 102, 101, 114, 34, 44, 34, 115, 100, 112, 34, 58, 34,
            92, 117, 48, 48, 48, 48, 92, 117, 48, 48, 49, 102, 127, 92, 98, 92, 102, 92, 110, 92, 114, 92, 116, 92, 34, 92, 92, 47,
            -61, -87, -16, -97, -104, -128, -30, -128, -88, -30, -128, -87, -62, -123, 60, 62, 38, 39, 34, 125,
        )
        assertEquals(String(expected, Charsets.UTF_8), SignalingCodec.encode(SignalingMessage.SdpOffer(sdp)))
    }

    /** `wait_secs` of a refusal: optional both ways, as in message.rs (also in fixtures/protocol). */
    @Test
    fun `the wait of a refusal is optional, and left out when there is none`() {
        val plain = """{"type":"session_reject","reason":"busy"}"""
        val told = """{"type":"session_reject","reason":"busy","wait_secs":40}"""
        assertEquals(SignalingMessage.SessionReject(RejectReason.BUSY), SignalingCodec.decode(plain))
        assertEquals(SignalingMessage.SessionReject(RejectReason.BUSY, 40u), SignalingCodec.decode(told))
        assertEquals(plain, SignalingCodec.encode(SignalingMessage.SessionReject(RejectReason.BUSY)))
        assertEquals(told, SignalingCodec.encode(SignalingMessage.SessionReject(RejectReason.BUSY, 40u)))
        // Read whole: the sender caps what it shows, not the codec.
        val most = """{"type":"session_reject","reason":"busy","wait_secs":4294967295}"""
        assertEquals(SignalingMessage.SessionReject(RejectReason.BUSY, UInt.MAX_VALUE), SignalingCodec.decode(most))
        assertEquals(most, SignalingCodec.encode(SignalingMessage.SessionReject(RejectReason.BUSY, UInt.MAX_VALUE)))
        listOf("-1", "4294967296", "\"40\"", "1.5").forEach { bad ->
            val input = """{"type":"session_reject","reason":"busy","wait_secs":$bad}"""
            assertThrows<ParseException>(input) { SignalingCodec.decode(input) }
        }
    }

    @Test
    fun `what Rust refuses is refused`() {
        listOf(
            """{"type":"session_reject","reason":0}""",
            """{"type":"ability","kind":"files","action":"deny","reason":1}""",
            """{"type":"ability","kind":"files","action":"deny","reason":null}""",
            """{"type":"ping","timestamp_ms":-0}""",
            """{"type":"ping","timestamp_ms":1.0}""",
            """{"type":"ping","timestamp_ms":1e3}""",
            """{"type":"session_request","sender_id":"s","display_name":"A","protocol_version":3,""" +
                """"capabilities":{"video_codecs":["h264"],"audio_codecs":[],"supports_cursor":true},"paired":null}""",
            """{"type":"pairing_challenge","receiver_pub_ecdh":"\ud800"}""",
        ).forEach { input -> assertThrows<ParseException>(input) { SignalingCodec.decode(input) } }
    }

    @Test
    fun `a repeated key is refused at any depth, escapes decoded first`() {
        val caps = """"video_codecs":["h264"],"audio_codecs":[],"supports_cursor":true"""
        val req = """"type":"session_request","sender_id":"s","display_name":"A","protocol_version":3"""
        listOf(
            """{"type":"ping","timestamp_ms":1,"timestamp\u005fms":2}""", // serde: duplicate field `timestamp_ms`
            """{"type":"ping","type":"ping","timestamp_ms":1}""", // serde: duplicate field `type`
            """{$req,"capabilities":{$caps,"audio_codecs":[]}}""", // serde: duplicate field `audio_codecs`
            """{"type":"ability","kind":"files","action":"deny","reason":"busy","reason":"denied"}""", // serde refuses
            // Stricter than serde, which accepts repeated *unknown* keys:
            """{"type":"ping","timestamp_ms":1,"x":1,"x":2}""",
            """{$req,"capabilities":{$caps,"z":[{"a":1,"a":2}]}}""",
        ).forEach { input -> assertThrows<ParseException>(input) { SignalingCodec.decode(input) } }
    }

    @Test
    fun `the same key in different objects, and keys inside strings, are not repeats`() {
        val accepted = listOf(
            """{"type":"session_request","sender_id":"s","display_name":"A","protocol_version":3,""" +
                """"capabilities":{"video_codecs":["h264"],"audio_codecs":[],"supports_cursor":true,""" +
                """"max_resolution":{"width":1,"height":2},"x":{"width":1}},"x":[{"x":1},{"x":2}]}""",
            """{"type":"sdp_offer","sdp":"\",\"sdp\":\"{\"type\":1}\\"}""",
        )
        accepted.forEach { SignalingCodec.read(it) }
    }

    @Test
    fun `files_only reads as false when missing, and only true is written`() {
        val cast = """{"type":"session_request","sender_id":"s","display_name":"A","protocol_version":3,""" +
            """"capabilities":{"video_codecs":["h264"],"audio_codecs":[],"max_resolution":null,""" +
            """"max_framerate":null,"supports_cursor":true},"paired":false}"""
        val missing = SignalingCodec.read(cast) as SignalingMessage.SessionRequest
        assertEquals(false, missing.filesOnly)
        assertEquals(cast, SignalingCodec.encode(missing), "false is not written")

        val explicit = SignalingCodec.read(cast.dropLast(1) + ""","files_only":false}""")
        assertEquals(cast, SignalingCodec.encode(explicit))

        val text = cast.dropLast(1) + ""","files_only":true}"""
        val files = SignalingCodec.read(text) as SignalingMessage.SessionRequest
        assertEquals(true, files.filesOnly)
        assertEquals(text, SignalingCodec.encode(files))
        assertEquals(files, SignalingCodec.read(SignalingCodec.encode(files)))
    }

    @Test
    fun `a unit variant ignores extra fields, as serde does`() {
        assertEquals(SignalingMessage.IceComplete, SignalingCodec.decode("""{"type":"ice_complete","x":1}"""))
    }
}
