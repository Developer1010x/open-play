package org.openplay.core.media

import android.content.Context
import java.io.Closeable
import java.util.concurrent.atomic.AtomicBoolean
import org.webrtc.DefaultVideoDecoderFactory
import org.webrtc.DefaultVideoEncoderFactory
import org.webrtc.EglBase
import org.webrtc.PeerConnectionFactory
import org.webrtc.audio.JavaAudioDeviceModule

/**
 * libwebrtc for one process: the GL context video is decoded into and drawn
 * from, and the factory every [ReceiverMedia] makes its connection with.
 *
 * Decoding is libwebrtc's default: a hardware `MediaCodec` decoder when the
 * device has one for the codec, else the platform's software one. Sound plays
 * through `JavaAudioDeviceModule`; nothing here records (a receiver adds no
 * local track, so the module never opens the microphone and the app needs no
 * `RECORD_AUDIO`).
 *
 * [withEncoder] is for the in-process loopback test, which needs a sending peer;
 * the app's receiver never encodes.
 */
class MediaEngine private constructor(
    val eglBase: EglBase,
    internal val factory: PeerConnectionFactory,
) : Closeable {
    private val closed = AtomicBoolean(false)

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        factory.dispose()
        eglBase.release()
    }

    companion object {
        /**
         * How long a frame is held before it is shown, at least and at most. libwebrtc
         * starts at next to nothing and takes about 25 seconds to learn that a tablet's
         * decoder needs 50 ms a frame and that Wi-Fi delivers unevenly; till then it
         * throws away every frame that is late, about half of them.
         */
        private const val PLAYOUT_MS = 120
        private const val PLAYOUT_MOST_MS = 2000

        private val initialized = AtomicBoolean(false)

        fun create(context: Context, withEncoder: Boolean = false): MediaEngine {
            val app = context.applicationContext
            if (initialized.compareAndSet(false, true)) {
                PeerConnectionFactory.initialize(
                    PeerConnectionFactory.InitializationOptions.builder(app)
                        .setFieldTrials("WebRTC-ForcePlayoutDelay/min_ms:$PLAYOUT_MS,max_ms:$PLAYOUT_MOST_MS/")
                        .createInitializationOptions(),
                )
            }
            val egl = EglBase.create()
            val audio = JavaAudioDeviceModule.builder(app)
                .setUseStereoOutput(true)
                .createAudioDeviceModule()
            val builder = PeerConnectionFactory.builder()
                .setAudioDeviceModule(audio)
                .setVideoDecoderFactory(DefaultVideoDecoderFactory(egl.eglBaseContext))
            if (withEncoder) {
                builder.setVideoEncoderFactory(DefaultVideoEncoderFactory(egl.eglBaseContext, true, true))
            }
            val factory = builder.createPeerConnectionFactory()
            // The factory holds its own reference.
            audio.release()
            return MediaEngine(egl, factory)
        }
    }
}
