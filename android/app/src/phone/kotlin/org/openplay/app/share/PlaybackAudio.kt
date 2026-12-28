package org.openplay.app.share

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Build
import android.annotation.TargetApi
import java.nio.ByteBuffer
import org.webrtc.audio.JavaAudioDeviceModule

/**
 * "Share phone sound" (#192): what other apps play, never the microphone.
 *
 * libwebrtc's audio module is built with its own recording **off**
 * (`setAudioRecordEnabled(false)`), so it never opens an `AudioRecord` on the
 * microphone. Its record thread then hands each empty 10 ms buffer to this
 * callback, which fills it from an `AudioRecord` built only with an
 * [AudioPlaybackCaptureConfiguration] on the share's [MediaProjection] (API 29+).
 * That capture takes media, game and unknown usages; Android leaves out every
 * app that set `allowAudioPlaybackCapture="false"` or a capture policy of none,
 * and calls, and the UI says so. The blocking read paces libwebrtc's thread.
 *
 * Off by default: the app builds this only when the user turned the switch on,
 * and Opus is offered only then.
 */
@TargetApi(29)
class PlaybackAudio(private val log: (String) -> Unit) : JavaAudioDeviceModule.AudioBufferCallback {
    @Volatile
    var projection: MediaProjection? = null

    private var record: AudioRecord? = null
    private var recordFormat = 0 to 0

    @Volatile
    private var closed = false

    /** Called on libwebrtc's record thread with an empty buffer of 10 ms. Returns the capture time. */
    override fun onBuffer(buffer: ByteBuffer, audioFormat: Int, channelCount: Int, sampleRate: Int, bytesRead: Int, captureTimeNs: Long): Long {
        val r = recordFor(sampleRate, channelCount)
        if (r == null) {
            // Not yet: silence, at the real pace.
            Thread.sleep(10)
            return captureTimeNs
        }
        buffer.clear()
        var read = 0
        while (read < buffer.capacity() && !closed) {
            val dup = buffer.duplicate()
            dup.position(read)
            val n = r.read(dup.slice(), buffer.capacity() - read, AudioRecord.READ_BLOCKING)
            if (n <= 0) break
            read += n
        }
        return captureTimeNs
    }

    @SuppressLint("MissingPermission") // RECORD_AUDIO is asked for before the switch can be on.
    private fun recordFor(sampleRate: Int, channels: Int): AudioRecord? {
        if (closed) return null
        record?.let { if (recordFormat == (sampleRate to channels)) return it }
        val p = projection ?: return null
        record?.release()
        record = null
        val config = AudioPlaybackCaptureConfiguration.Builder(p)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
            .addMatchingUsage(AudioAttributes.USAGE_GAME)
            .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
            .build()
        val mask = if (channels == 2) AudioFormat.CHANNEL_IN_STEREO else AudioFormat.CHANNEL_IN_MONO
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(sampleRate)
            .setChannelMask(mask)
            .build()
        val min = AudioRecord.getMinBufferSize(sampleRate, mask, AudioFormat.ENCODING_PCM_16BIT)
        return try {
            AudioRecord.Builder()
                .setAudioFormat(format)
                .setBufferSizeInBytes(maxOf(min, sampleRate / 10 * channels * 2))
                .setAudioPlaybackCaptureConfig(config)
                .build()
                .also {
                    it.startRecording()
                    record = it
                    recordFormat = sampleRate to channels
                    log("sound: capturing other apps' playback, $sampleRate Hz, $channels ch")
                }
        } catch (e: Exception) {
            log("sound: playback capture refused: ${e.javaClass.simpleName}")
            closed = true
            null
        }
    }

    /** Stops and releases the playback capture; no buffer is filled after this. */
    fun close() {
        closed = true
        record?.let {
            try {
                it.stop()
            } catch (_: IllegalStateException) {
            }
            it.release()
        }
        record = null
    }

    companion object {
        val supported: Boolean get() = Build.VERSION.SDK_INT >= 29
    }
}
