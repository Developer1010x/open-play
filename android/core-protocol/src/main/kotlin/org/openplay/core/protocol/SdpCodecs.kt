package org.openplay.core.protocol

/**
 * The codec rule for the SDP answer an Android receiver sends
 * (docs/android-receiver-design.md, section 6: "Keep SDP to H.264 and Opus
 * only"). The sender offers H.264 video (`SenderPipeline`), Opus sound when it
 * shares sound, and a data channel; a stock libwebrtc answer could name codecs
 * the sender cannot send, or grow past [MAX_SDP_BYTES], which the sender's
 * `validate()` refuses.
 *
 * The media layer limits the codecs itself (transceiver codec preferences); this
 * check runs on the answer it produced, before it is applied or sent, so that a
 * library change cannot slip a VP8 answer or an oversized one past us.
 * Pure Kotlin so it runs on the desktop JVM.
 */
object SdpCodecs {
    /** Codec names allowed in an active `m=video` section. `rtx` only as H.264's retransmission. */
    private val VIDEO = setOf("h264", "rtx")

    /** Codec names allowed in an active `m=audio` section. */
    private val AUDIO = setOf("opus")

    /**
     * Why [sdp] is not an answer we may send, or null if it is one. The reason
     * names a rule and a codec name, never the SDP itself.
     */
    fun answerProblem(sdp: String): String? {
        val bytes = sdp.toByteArray(Charsets.UTF_8).size
        if (bytes > MAX_SDP_BYTES) return "answer is $bytes bytes, over $MAX_SDP_BYTES"
        for (section in sections(sdp)) {
            if (section.port == 0) continue // rejected line, carries nothing
            when (section.media) {
                "video" -> {
                    val names = section.payloadTypes.map { section.codecs[it] }
                    if (names.any { it == null }) return "video payload type without rtpmap"
                    val bad = names.filterNotNull().firstOrNull { it !in VIDEO }
                    if (bad != null) return "video codec $bad is not H.264"
                    if ("h264" !in names) return "video section has no H.264"
                    for (pt in section.payloadTypes.filter { section.codecs[it] == "rtx" }) {
                        val apt = section.apt[pt]
                        if (apt == null || section.codecs[apt] != "h264") return "rtx not tied to H.264"
                    }
                }
                "audio" -> {
                    val names = section.payloadTypes.map { section.codecs[it] }
                    if (names.any { it == null }) return "audio payload type without rtpmap"
                    val bad = names.filterNotNull().firstOrNull { it !in AUDIO }
                    if (bad != null) return "audio codec $bad is not Opus"
                }
                "application" -> {}
                else -> return "unexpected media section ${section.media.take(16)}"
            }
        }
        return null
    }

    private val BASELINE = Regex("profile-level-id=42([0-9a-fA-F]{2})([0-9a-fA-F]{2})")

    /**
     * [sdp], an offer, with plain Baseline H.264 named as Constrained Baseline,
     * for libwebrtc. libwebrtc answers H.264 only when the profile is one its
     * decoders list, and they list Constrained Baseline (`42e0..`), never plain
     * Baseline (`4200..`), which is what Apple's encoder writes for the same
     * stream. With no match it rejects the video section, and the cast has no
     * picture. The two profiles differ only in tools (FMO, ASO, redundant
     * slices) that no encoder OpenPlay uses produces. The level is kept.
     */
    fun offerForLibwebrtc(sdp: String): String = BASELINE.replace(sdp) { match ->
        val flags = match.groupValues[1].toInt(16)
        // Plain Baseline is constraint_set1 clear and the reserved bits zero.
        if (flags and 0x4f == 0) "profile-level-id=42e0${match.groupValues[2]}" else match.value
    }

    private class Section(val media: String, val port: Int, val payloadTypes: List<String>) {
        /** Payload type to lower-case codec name, from `a=rtpmap`. */
        val codecs = HashMap<String, String>()

        /** rtx payload type to the payload type it repairs, from `a=fmtp:<pt> apt=<pt>`. */
        val apt = HashMap<String, String>()
    }

    private fun sections(sdp: String): List<Section> {
        val out = ArrayList<Section>()
        for (raw in sdp.split('\n')) {
            val line = raw.trimEnd('\r')
            if (line.startsWith("m=")) {
                val parts = line.substring(2).split(' ')
                val port = parts.getOrNull(1)?.toIntOrNull() ?: -1
                out += Section(parts[0], port, if (parts.size > 3) parts.drop(3) else emptyList())
                continue
            }
            val section = out.lastOrNull() ?: continue
            if (line.startsWith("a=rtpmap:")) {
                val pt = line.substring(9).substringBefore(' ')
                val name = line.substringAfter(' ', "").substringBefore('/').lowercase()
                section.codecs[pt] = name
            } else if (line.startsWith("a=fmtp:")) {
                val pt = line.substring(7).substringBefore(' ')
                line.substringAfter(' ', "").split(';').map { it.trim() }
                    .firstOrNull { it.startsWith("apt=") }
                    ?.let { section.apt[pt] = it.removePrefix("apt=") }
            }
        }
        return out
    }
}
