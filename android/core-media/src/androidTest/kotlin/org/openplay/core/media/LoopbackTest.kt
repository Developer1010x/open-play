package org.openplay.core.media

import android.test.InstrumentationTestCase
import android.util.Log
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.openplay.core.protocol.SignalingMessage
import org.webrtc.AudioTrackSink
import org.webrtc.DataChannel
import org.webrtc.IceCandidate
import org.webrtc.JavaI420Buffer
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.MediaStreamTrack
import org.webrtc.PeerConnection
import org.webrtc.RtpTransceiver
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.VideoFrame
import org.webrtc.VideoSink

/**
 * Two connections in one process on the device: a libwebrtc sender with a
 * synthetic picture, offering H.264 only, and [ReceiverMedia] answering it. It
 * proves the answerer, the codec check, trickle ICE both ways through
 * [SignalingMessage]s, and H.264 decode on this device, without a computer.
 *
 * A device whose libwebrtc has no H.264 encoder cannot send here; the test then
 * fails saying so (it is not skipped: A0 wants that answer written down).
 */
class LoopbackTest : InstrumentationTestCase() {
    fun testH264LoopbackDecodesFrames() {
        val engine = MediaEngine.create(instrumentation.targetContext, withEncoder = true)
        val h264 = engine.factory.getRtpSenderCapabilities(MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO)
            .codecs.filter { it.name.equals("H264", ignoreCase = true) }
        assertTrue("this device's libwebrtc has no H.264 encoder", h264.isNotEmpty())

        val failure = AtomicReference<String?>(null)
        val firstFrame = CountDownLatch(1)
        val firstFrameMs = AtomicReference(0L)
        lateinit var sender: PeerConnection
        val receiver = ReceiverMedia(
            engine,
            signaling = { message ->
                when (message) {
                    is SignalingMessage.SdpAnswer ->
                        sender.setRemoteDescription(Quiet("sender set answer", failure), SessionDescription(SessionDescription.Type.ANSWER, message.sdp))
                    is SignalingMessage.IceCandidate ->
                        sender.addIceCandidate(IceCandidate(message.sdpMid ?: "", message.sdpMlineIndex!!.toInt(), message.candidate))
                    else -> {}
                }
            },
            video = VideoSink { },
            listener = object : ReceiverMedia.Listener {
                override fun onFirstFrame(msSinceOffer: Long, width: Int, height: Int) {
                    firstFrameMs.set(msSinceOffer)
                    firstFrame.countDown()
                }

                override fun onFailed(reason: String) {
                    failure.set(reason)
                    firstFrame.countDown()
                }
            },
            log = { Log.i(TAG, it) },
        )

        val config = PeerConnection.RTCConfiguration(emptyList()).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
            bundlePolicy = PeerConnection.BundlePolicy.MAXBUNDLE
        }
        sender = engine.factory.createPeerConnection(config, object : NoOpObserver() {
            override fun onIceCandidate(candidate: IceCandidate) =
                receiver.onSessionMessage(SignalingMessage.IceCandidate(candidate.sdp, null, candidate.sdpMLineIndex.toUInt()))
        })!!
        val source = engine.factory.createVideoSource(false)
        val track = engine.factory.createVideoTrack("v", source)
        val transceiver = sender.addTransceiver(track, RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.SEND_ONLY))
        assertTrue(transceiver.setCodecPreferences(h264).isSuccess)

        val pusher = FramePusher(source.capturerObserver)
        pusher.start()
        try {
            sender.createOffer(object : Quiet("sender create offer", failure) {
                override fun onCreateSuccess(offer: SessionDescription) {
                    sender.setLocalDescription(Quiet("sender set offer", failure), offer)
                    receiver.onSessionMessage(SignalingMessage.SdpOffer(offer.description))
                }
            }, MediaConstraints())

            assertTrue("no frame within 20 s", firstFrame.await(20, TimeUnit.SECONDS))
            assertNull(failure.get(), failure.get())
            Thread.sleep(MEASURE_MS)
            val stats = AtomicReference<MediaStats>()
            val got = CountDownLatch(1)
            receiver.stats { stats.set(it); got.countDown() }
            assertTrue(got.await(5, TimeUnit.SECONDS))
            val s = stats.get()
            Log.i(TAG, "A0 loopback first_frame_ms=${firstFrameMs.get()} codec=${s.videoCodec} decoder=${s.decoder} " +
                "frames_decoded=${s.framesDecoded} fps=${s.framesPerSecond} decode_ms=${"%.2f".format(s.decodeMsPerFrame)} " +
                "size=${s.width}x${s.height} rendered=${receiver.framesRendered}")
            assertEquals("video/H264", s.videoCodec)
            assertTrue("too few frames decoded: ${s.framesDecoded}", s.framesDecoded >= 30)
        } finally {
            pusher.stop()
            receiver.close()
            sender.dispose()
            source.dispose()
            engine.close()
        }
    }

    /**
     * The tap of the cast's decoded sound (live captions, #194): nothing until a
     * sink is set, 16-bit PCM while it is, nothing after it is taken away. The
     * sending side needs no microphone: what is decoded may well be silence.
     */
    fun testSoundSinkIsFedOnlyWhileSet() {
        val engine = MediaEngine.create(instrumentation.targetContext)
        val failure = AtomicReference<String?>(null)
        val soundTrack = CountDownLatch(1)
        lateinit var sender: PeerConnection
        val receiver = ReceiverMedia(
            engine,
            signaling = { message ->
                when (message) {
                    is SignalingMessage.SdpAnswer ->
                        sender.setRemoteDescription(Quiet("sender set answer", failure), SessionDescription(SessionDescription.Type.ANSWER, message.sdp))
                    is SignalingMessage.IceCandidate ->
                        sender.addIceCandidate(IceCandidate(message.sdpMid ?: "", message.sdpMlineIndex!!.toInt(), message.candidate))
                    else -> {}
                }
            },
            video = VideoSink { },
            listener = object : ReceiverMedia.Listener {
                override fun onSoundTrack() = soundTrack.countDown()

                override fun onFailed(reason: String) { failure.set(reason) }
            },
            log = { Log.i(TAG, it) },
        )
        val config = PeerConnection.RTCConfiguration(emptyList()).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
            bundlePolicy = PeerConnection.BundlePolicy.MAXBUNDLE
        }
        sender = engine.factory.createPeerConnection(config, object : NoOpObserver() {
            override fun onIceCandidate(candidate: IceCandidate) =
                receiver.onSessionMessage(SignalingMessage.IceCandidate(candidate.sdp, null, candidate.sdpMLineIndex.toUInt()))
        })!!
        val source = engine.factory.createAudioSource(MediaConstraints())
        val track = engine.factory.createAudioTrack("a", source)
        sender.addTransceiver(track, RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.SEND_ONLY))

        val pieces = AtomicInteger()
        val frames = AtomicInteger()
        val bits = AtomicInteger()
        val rate = AtomicInteger()
        val sink = AudioTrackSink { _, bitsPerSample, sampleRate, _, count, _ ->
            bits.set(bitsPerSample)
            rate.set(sampleRate)
            frames.addAndGet(count)
            pieces.incrementAndGet()
        }
        try {
            // Set before there is a track: it must be attached when the track comes.
            receiver.setAudioSink(sink)
            sender.createOffer(object : Quiet("sender create offer", failure) {
                override fun onCreateSuccess(offer: SessionDescription) {
                    sender.setLocalDescription(Quiet("sender set offer", failure), offer)
                    receiver.onSessionMessage(SignalingMessage.SdpOffer(offer.description))
                }
            }, MediaConstraints())

            assertTrue("no sound track within 20 s", soundTrack.await(20, TimeUnit.SECONDS))
            assertTrue(receiver.hasSound)
            val end = System.currentTimeMillis() + 20_000
            while (pieces.get() < 100 && System.currentTimeMillis() < end) Thread.sleep(50)
            assertNull(failure.get(), failure.get())
            assertTrue("the sink was fed ${pieces.get()} pieces", pieces.get() >= 100)
            assertEquals(16, bits.get())

            receiver.setAudioSink(null)
            Thread.sleep(500)
            val after = pieces.get()
            Thread.sleep(1_000)
            assertEquals("fed after the sink was taken away", after, pieces.get())
            Log.i(TAG, "sound sink pieces=$after frames=${frames.get()} rate=${rate.get()} bits=${bits.get()}")

            receiver.setAudioSink(sink)
            Thread.sleep(500)
            assertTrue("not fed again", pieces.get() > after)
        } finally {
            // Closing with the sink still set must take it away.
            receiver.close()
            val closedAt = pieces.get()
            Thread.sleep(300)
            assertEquals(closedAt, pieces.get())
            sender.dispose()
            source.dispose()
            engine.close()
        }
    }

    /** A moving 640x480 picture at 30 fps. */
    private class FramePusher(private val observer: org.webrtc.CapturerObserver) {
        @Volatile private var running = true
        private val thread = Thread {
            observer.onCapturerStarted(true)
            var n = 0
            while (running) {
                val buffer = JavaI420Buffer.allocate(640, 480)
                val y = buffer.dataY
                for (i in 0 until y.capacity()) y.put(i, ((i + n * 4) and 0xff).toByte())
                val frame = VideoFrame(buffer, 0, System.nanoTime())
                observer.onFrameCaptured(frame)
                frame.release()
                n++
                Thread.sleep(33)
            }
            observer.onCapturerStopped()
        }

        fun start() = thread.start()

        fun stop() {
            running = false
            thread.join(2000)
        }
    }

    private open class Quiet(private val step: String, private val failure: AtomicReference<String?>) : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription) {}

        override fun onSetSuccess() {}

        override fun onCreateFailure(error: String?) { failure.compareAndSet(null, "$step: $error") }

        override fun onSetFailure(error: String?) { failure.compareAndSet(null, "$step: $error") }
    }

    private open class NoOpObserver : PeerConnection.Observer {
        override fun onSignalingChange(state: PeerConnection.SignalingState) {}
        override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) {}
        override fun onIceConnectionReceivingChange(receiving: Boolean) {}
        override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) {}
        override fun onIceCandidate(candidate: IceCandidate) {}
        override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) {}
        override fun onAddStream(stream: MediaStream) {}
        override fun onRemoveStream(stream: MediaStream) {}
        override fun onDataChannel(channel: DataChannel) {}
        override fun onRenegotiationNeeded() {}
    }

    companion object {
        const val TAG = "OpenPlayA0"
        const val MEASURE_MS = 5000L
    }
}
