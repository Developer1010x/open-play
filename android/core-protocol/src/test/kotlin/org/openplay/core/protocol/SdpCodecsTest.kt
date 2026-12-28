package org.openplay.core.protocol

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

/**
 * [SdpCodecs]: how the H.264 profile in an offer is read, and which SDP answers pass the H.264 and Opus rule and
 * which are refused.
 */
class SdpCodecsTest {
    private fun answer(video: String, audio: String = OPUS_AUDIO) = HEADER + video + audio + DATA

    @Test
    fun `an offer of plain Baseline H264 is read as Constrained Baseline, level kept`() {
        // What Apple's encoder writes for a 3420x2224 screen (a real offer, 25 Dec 2026).
        val fmtp = "a=fmtp:96 packetization-mode=1;profile-level-id=420033;level-asymmetry-allowed=1\r\n"
        val out = SdpCodecs.offerForLibwebrtc(HEADER + H264_VIDEO + fmtp)
        assertEquals(HEADER + H264_VIDEO + fmtp.replace("420033", "42e033"), out)
        // constraint_set0 alone is still plain Baseline.
        assertEquals("a=fmtp:96 profile-level-id=42e01f", SdpCodecs.offerForLibwebrtc("a=fmtp:96 profile-level-id=42801f"))
    }

    @Test
    fun `other H264 profiles in an offer are left as they are`() {
        for (id in listOf("42e01f", "42c01f", "4d0028", "640032", "420133")) {
            val sdp = HEADER + H264_VIDEO + "a=fmtp:96 profile-level-id=$id;packetization-mode=1\r\n"
            assertEquals(sdp, SdpCodecs.offerForLibwebrtc(sdp), id)
        }
    }

    @Test
    fun `an H264 and Opus answer with a data channel passes`() {
        assertNull(SdpCodecs.answerProblem(answer(H264_VIDEO)))
    }

    @Test
    fun `H264 with its rtx passes`() {
        val video = H264_VIDEO.replace("96\r\n", "96 97\r\n") + "a=rtpmap:97 rtx/90000\r\na=fmtp:97 apt=96\r\n"
        assertNull(SdpCodecs.answerProblem(answer(video)))
    }

    @Test
    fun `a VP8 video answer is refused`() {
        val video = "m=video 9 UDP/TLS/RTP/SAVPF 100\r\na=rtpmap:100 VP8/90000\r\n"
        assertEquals("video codec vp8 is not H.264", SdpCodecs.answerProblem(answer(video)))
    }

    @Test
    fun `VP8 next to H264 is refused`() {
        val video = H264_VIDEO.replace("96\r\n", "96 100\r\n") + "a=rtpmap:100 VP8/90000\r\n"
        assertEquals("video codec vp8 is not H.264", SdpCodecs.answerProblem(answer(video)))
    }

    @Test
    fun `rtx that repairs another codec is refused`() {
        val video = H264_VIDEO.replace("96\r\n", "96 97\r\n") + "a=rtpmap:97 rtx/90000\r\na=fmtp:97 apt=100\r\n"
        assertEquals("rtx not tied to H.264", SdpCodecs.answerProblem(answer(video)))
    }

    @Test
    fun `a payload type with no rtpmap is refused`() {
        val video = H264_VIDEO.replace("96\r\n", "96 98\r\n")
        assertEquals("video payload type without rtpmap", SdpCodecs.answerProblem(answer(video)))
    }

    @Test
    fun `a non-Opus audio codec is refused`() {
        val audio = "m=audio 9 UDP/TLS/RTP/SAVPF 0\r\na=rtpmap:0 PCMU/8000\r\n"
        assertEquals("audio codec pcmu is not Opus", SdpCodecs.answerProblem(answer(H264_VIDEO, audio)))
    }

    @Test
    fun `a rejected line is not checked`() {
        val audio = "m=audio 0 UDP/TLS/RTP/SAVPF 0\r\na=rtpmap:0 PCMU/8000\r\n"
        assertNull(SdpCodecs.answerProblem(answer(H264_VIDEO, audio)))
    }

    @Test
    fun `an answer over the wire limit is refused, one at the limit passes`() {
        val base = answer(H264_VIDEO)
        val pad = MAX_SDP_BYTES - base.toByteArray().size
        val atLimit = base + "a=x:" + "y".repeat(pad - 6) + "\r\n"
        assertEquals(MAX_SDP_BYTES, atLimit.toByteArray().size)
        assertNull(SdpCodecs.answerProblem(atLimit))
        assertNotNull(SdpCodecs.answerProblem(atLimit + "z"))
    }

    @Test
    fun `a video section without H264 is refused`() {
        val video = "m=video 9 UDP/TLS/RTP/SAVPF 97\r\na=rtpmap:97 rtx/90000\r\na=fmtp:97 apt=96\r\n"
        assertEquals("video section has no H.264", SdpCodecs.answerProblem(answer(video)))
    }

    private companion object {
        const val HEADER = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0 1 2\r\n"
        const val H264_VIDEO = "m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\na=recvonly\r\n" +
            "a=rtpmap:96 H264/90000\r\na=fmtp:96 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f\r\n"
        const val OPUS_AUDIO = "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:1\r\na=rtpmap:111 opus/48000/2\r\n"
        const val DATA = "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:2\r\n"
    }
}
