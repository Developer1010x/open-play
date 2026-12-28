package org.openplay.app.share

import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Build
import kotlin.math.PI
import kotlin.math.sin

/**
 * A 440 Hz tone played as media, for checking "Share phone sound" on a device
 * with no music app (the emulator). Debug builds only: [ShareActivity] starts it
 * only when `BuildConfig.DEBUG` and the intent asks (`--ez test_tone true`).
 * `--es test_tone_policy none` plays it as an app that opted out of capture
 * (`ALLOW_CAPTURE_BY_NONE`), which must reach the receiver as silence.
 */
class TestTone(private val optedOut: Boolean) {
    @Volatile
    private var running = false
    private var thread: Thread? = null

    /** Starts playing the tone on a thread of its own. */
    fun start() {
        running = true
        thread = Thread({ play() }, "openplay-test-tone").apply {
            isDaemon = true
            start()
        }
        ShareService.log("test tone: playing${if (optedOut) ", capture not allowed" else ""}")
    }

    /** Tells the playing thread to end; it stops and releases the audio track. */
    fun stop() {
        running = false
    }

    private fun play() {
        val rate = 48_000
        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .apply { if (optedOut && Build.VERSION.SDK_INT >= 29) setAllowedCapturePolicy(AudioAttributes.ALLOW_CAPTURE_BY_NONE) }
            .build()
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(rate)
            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
            .build()
        val frames = rate / 50
        val track = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(format)
            .setBufferSizeInBytes(frames * 4 * 4)
            .build()
        track.play()
        val buffer = ShortArray(frames * 2)
        var phase = 0.0
        val step = 2 * PI * 440 / rate
        while (running) {
            for (i in 0 until frames) {
                val v = (sin(phase) * 8000).toInt().toShort()
                buffer[2 * i] = v
                buffer[2 * i + 1] = v
                phase += step
            }
            track.write(buffer, 0, buffer.size)
        }
        track.stop()
        track.release()
    }

    companion object {
        fun fromIntent(intent: Intent): TestTone? =
            if (intent.getBooleanExtra("test_tone", false)) TestTone(intent.getStringExtra("test_tone_policy") == "none") else null
    }
}
