package org.openplay.app.share

import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build
import org.webrtc.EglBase
import org.webrtc.HardwareVideoEncoderFactory
import org.webrtc.VideoCodecInfo
import org.webrtc.VideoEncoder
import org.webrtc.VideoEncoderFactory

/**
 * H.264 only, because the receiver's gate refuses anything else. libwebrtc's own
 * [HardwareVideoEncoderFactory] is asked first (on a phone it knows, it encodes
 * from the GPU texture); when it has nothing, which is the case for every
 * encoder whose name is not on its list and for the emulator's software
 * `c2.android.avc.encoder` (docs/android-receiver-design.md, 17.3), the
 * platform's own `MediaCodec` encoder is used through [MediaCodecH264Encoder].
 * Never a hard-coded encoder name: the platform's list is read at run time, in
 * the spirit of `probe_best_encoder()`.
 *
 * Offers one format: Constrained Baseline, level 3.1, packetization-mode 1 (what
 * `rtph264depay` on the receiver takes, and what every H.264 encoder can make).
 */
class ShareEncoderFactory(egl: EglBase.Context?, private val log: (String) -> Unit) : VideoEncoderFactory {
    private val hardware = HardwareVideoEncoderFactory(egl, false, false)

    override fun getSupportedCodecs(): Array<VideoCodecInfo> =
        if (MediaCodecH264Encoder.pick() != null) arrayOf(H264) else emptyArray()

    override fun createEncoder(info: VideoCodecInfo): VideoEncoder? {
        if (!info.name.equals("H264", ignoreCase = true)) return null
        hardware.createEncoder(info)?.let {
            log("encoder: libwebrtc hardware ${it.implementationName}")
            return it
        }
        val pick = MediaCodecH264Encoder.pick() ?: return null
        log("encoder: platform MediaCodec ${pick.name}")
        return MediaCodecH264Encoder(pick, log)
    }

    companion object {
        val H264 = VideoCodecInfo(
            "H264",
            mapOf(
                "profile-level-id" to "42e01f",
                "level-asymmetry-allowed" to "1",
                "packetization-mode" to "1",
            ),
            emptyList(),
        )

        /** Every H.264 encoder on this device, hardware first (for the status page and the logs). */
        fun describe(): String = MediaCodecH264Encoder.candidates().joinToString { it.name }
    }
}

/** One platform encoder and the input colour layout it takes. */
class EncoderChoice(val name: String, val colorFormat: Int, val hardware: Boolean)

internal fun MediaCodecInfo.isHardware(): Boolean =
    if (Build.VERSION.SDK_INT >= 29) isHardwareAccelerated else !(name.startsWith("c2.android.") || name.startsWith("OMX.google."))

internal fun codecList(): List<MediaCodecInfo> = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.toList()
