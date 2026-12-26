package org.openplay.core.media

import org.webrtc.RTCStatsReport

/**
 * The receiving numbers A0 asks for, from libwebrtc's `getStats` (`inbound-rtp`
 * of the video, and its `codec`). Counters are totals since the connection
 * started; [bitrateKbps] is over the interval since the previous sample.
 */
data class MediaStats(
    /** `codec.mimeType` of the video, such as `video/H264`; null before media. */
    val videoCodec: String?,
    /** Which decoder libwebrtc used (`decoderImplementation`), such as `MediaCodec` or a codec name. */
    val decoder: String?,
    val framesDecoded: Long,
    val framesDropped: Long,
    val framesPerSecond: Double,
    /** `totalDecodeTime / framesDecoded`, in milliseconds. */
    val decodeMsPerFrame: Double,
    val width: Int,
    val height: Int,
    val videoBytes: Long,
    val audioBytes: Long,
    val packetsLost: Long,
    val bitrateKbps: Double,
    /** Video only, for the bitrate decision (`BitrateController`). */
    val videoPacketsReceived: Long,
    val videoPacketsLost: Long,
    val videoJitterMs: Double,
) {
    companion object {
        /** Reads [report]; [previous] (and its time) gives the bitrate. */
        fun from(report: RTCStatsReport, previous: MediaStats?, intervalSeconds: Double): MediaStats {
            val all = report.statsMap.values
            val video = all.firstOrNull { it.type == "inbound-rtp" && it.members["kind"] == "video" }?.members
            val audio = all.firstOrNull { it.type == "inbound-rtp" && it.members["kind"] == "audio" }?.members
            val codec = video?.get("codecId")?.let { id -> report.statsMap[id as? String]?.members?.get("mimeType") as? String }
            val decoded = video.long("framesDecoded")
            val bytes = video.long("bytesReceived")
            val bitrate = if (previous != null && intervalSeconds > 0) {
                (bytes - previous.videoBytes + audio.long("bytesReceived") - previous.audioBytes) * 8 / 1000.0 / intervalSeconds
            } else {
                0.0
            }
            return MediaStats(
                videoCodec = codec,
                decoder = video?.get("decoderImplementation") as? String,
                framesDecoded = decoded,
                framesDropped = video.long("framesDropped"),
                framesPerSecond = video.double("framesPerSecond"),
                decodeMsPerFrame = if (decoded > 0) video.double("totalDecodeTime") * 1000 / decoded else 0.0,
                width = video.long("frameWidth").toInt(),
                height = video.long("frameHeight").toInt(),
                videoBytes = bytes,
                audioBytes = audio.long("bytesReceived"),
                packetsLost = video.long("packetsLost") + audio.long("packetsLost"),
                bitrateKbps = bitrate,
                videoPacketsReceived = video.long("packetsReceived"),
                videoPacketsLost = video.long("packetsLost"),
                videoJitterMs = video.double("jitter") * 1000,
            )
        }

        private fun Map<String, Any>?.long(key: String): Long = (this?.get(key) as? Number)?.toLong() ?: 0

        private fun Map<String, Any>?.double(key: String): Double = (this?.get(key) as? Number)?.toDouble() ?: 0.0
    }
}
