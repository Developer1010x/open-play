package org.openplay.app.share

import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjection
import java.io.Closeable
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import org.openplay.core.protocol.MAX_CANDIDATE_BYTES
import org.openplay.core.protocol.MAX_MLINE_INDEX
import org.openplay.core.protocol.MAX_SDP_BYTES
import org.openplay.core.protocol.SignalingMessage
import org.webrtc.AudioSource
import org.webrtc.AudioTrack
import org.webrtc.DataChannel
import org.webrtc.EglBase
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.MediaStreamTrack
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory
import org.webrtc.RtpParameters
import org.webrtc.RtpReceiver
import org.webrtc.RtpTransceiver
import org.webrtc.ScreenCapturerAndroid
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.SurfaceTextureHelper
import org.webrtc.VideoSource
import org.webrtc.VideoTrack
import org.webrtc.audio.JavaAudioDeviceModule

/**
 * The phone's screen (and, when asked, its sound) as libwebrtc tracks, for one
 * share. Capture starts once, from the consent the user just gave
 * ([projectionData], never stored), and outlives each [SenderPeer]: a lost
 * session reconnects with a new peer on the same capture (Android 14 lets a
 * projection make one virtual display only).
 *
 * The capture is scaled so its long side is at most [MAX_LONG_SIDE] and both
 * sides are even (what H.264 encoders take), at [FPS] frames a second.
 */
class ShareMedia(
    context: Context,
    projectionData: Intent,
    withSound: Boolean,
    screenWidth: Int,
    screenHeight: Int,
    private val onProjectionStopped: () -> Unit,
    private val log: (String) -> Unit,
) : Closeable {
    private val egl = EglBase.create()
    private val sound: PlaybackAudio? = if (withSound && PlaybackAudio.supported) PlaybackAudio(log) else null
    private val factory: PeerConnectionFactory
    private val helper: SurfaceTextureHelper
    private val capturer: ScreenCapturerAndroid
    private val videoSource: VideoSource
    val videoTrack: VideoTrack
    private val audioSource: AudioSource?
    val audioTrack: AudioTrack?
    val width: Int
    val height: Int
    private val closed = AtomicBoolean(false)

    init {
        if (initialized.compareAndSet(false, true)) {
            PeerConnectionFactory.initialize(
                PeerConnectionFactory.InitializationOptions.builder(context.applicationContext).createInitializationOptions(),
            )
        }
        val adm = JavaAudioDeviceModule.builder(context.applicationContext)
            .setUseStereoInput(true)
            .setInputSampleRate(48_000)
            .apply { sound?.let { setAudioBufferCallback(it) } }
            .createAudioDeviceModule()
        // Never the microphone: libwebrtc's own AudioRecord stays off, and only
        // PlaybackAudio fills the buffers.
        adm.setAudioRecordEnabled(false)
        factory = PeerConnectionFactory.builder()
            .setAudioDeviceModule(adm)
            .setVideoEncoderFactory(ShareEncoderFactory(egl.eglBaseContext, log))
            .createPeerConnectionFactory()
        adm.release()

        val (w, h) = captureSize(screenWidth, screenHeight)
        width = w
        height = h
        helper = SurfaceTextureHelper.create("openplay-capture", egl.eglBaseContext)
        videoSource = factory.createVideoSource(true)
        capturer = ScreenCapturerAndroid(projectionData, object : MediaProjection.Callback() {
            override fun onStop() {
                log("capture: the projection ended")
                onProjectionStopped()
            }
        })
        capturer.initialize(helper, context.applicationContext, videoSource.capturerObserver)
        capturer.startCapture(w, h, FPS)
        log("capture: ${w}x$h at $FPS fps (screen ${screenWidth}x$screenHeight)")
        videoTrack = factory.createVideoTrack("openplay-screen", videoSource)
        if (sound != null) {
            sound.projection = capturer.mediaProjection
            audioSource = factory.createAudioSource(MediaConstraints())
            audioTrack = factory.createAudioTrack("openplay-sound", audioSource)
        } else {
            audioSource = null
            audioTrack = null
        }
    }

    /** A new offering peer on the same capture, for one signaling session. */
    fun newPeer(
        signaling: (SignalingMessage) -> Unit,
        listener: SenderPeer.Listener,
        maxBitrateKbps: UInt,
        dataChannels: Boolean,
        iceServers: List<String>,
    ): SenderPeer = SenderPeer(factory, videoTrack, audioTrack, signaling, listener, maxBitrateKbps, dataChannels, log, iceServers)

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        try {
            capturer.stopCapture()
        } catch (_: Exception) {
        }
        capturer.dispose()
        sound?.close()
        videoTrack.dispose()
        audioTrack?.dispose()
        videoSource.dispose()
        audioSource?.dispose()
        helper.dispose()
        factory.dispose()
        egl.release()
    }

    companion object {
        private val initialized = AtomicBoolean(false)

        /** `BASE_CHANNEL_LABEL` (data_channel.rs): set up for data, carries nothing. */
        const val BASE_CHANNEL_LABEL = "openplay"
        const val MAX_LONG_SIDE = 1280
        const val FPS = 30

        /**
         * The least to send when the receiver allows [targetKbps]. The receiver
         * watches the losses and lowers its target when the link is really full,
         * so half of that is safe; more than 1500 is not needed for sharp text.
         */
        fun leastKbps(targetKbps: Int): Int = minOf(1500, targetKbps / 2)

        /** Scaled so the long side is at most [MAX_LONG_SIDE], both sides even. */
        fun captureSize(w: Int, h: Int): Pair<Int, Int> {
            val scale = minOf(1.0, MAX_LONG_SIDE.toDouble() / maxOf(w, h, 1))
            fun even(v: Double) = maxOf(2, (v.toInt() / 2) * 2)
            return even(w * scale) to even(h * scale)
        }
    }
}

/**
 * The offering side of one share, `Role::Offerer` as the Linux sender's
 * `WebRtcPeer`: H.264 (and its rtx) for video and Opus for sound, by codec
 * preferences, so the offer carries nothing the receiver cannot take, and is
 * under the receiver's 16 KiB limit. Candidates trickle both ways; ones from the
 * receiver that arrive before its answer are held. No STUN or TURN: host
 * candidates only, as on the computer.
 *
 * When the receiver said it carries data channels, the base channel
 * (`openplay`, `BASE_CHANNEL_LABEL` in data_channel.rs) is opened before the
 * offer, so the offer has a data section and an ability's channel can open
 * later without a new offer ([openChannel]). It carries nothing.
 *
 * Everything runs on one thread of its own. Logs carry states and sizes, never
 * SDP, candidates or addresses.
 */
class SenderPeer internal constructor(
    private val factory: PeerConnectionFactory,
    video: VideoTrack,
    audio: AudioTrack?,
    private val signaling: (SignalingMessage) -> Unit,
    private val listener: Listener,
    maxBitrateKbps: UInt,
    private val dataChannels: Boolean,
    private val log: (String) -> Unit,
    /** STUN servers; empty for every share on this network (`ReceiverTarget.iceServers`). */
    iceServers: List<String>,
) : Closeable {
    /** Told when the peer connection is up, and when the media cannot go on. */
    interface Listener {
        fun onConnected() {}

        /** The media cannot go on: [reason] names a step, never content. */
        fun onFailed(reason: String) {}
    }

    private val thread = Executors.newSingleThreadExecutor { r -> Thread(r, "openplay-share-peer").apply { isDaemon = true } }
    private val closed = AtomicBoolean(false)
    private val failed = AtomicBoolean(false)
    private var pc: PeerConnection? = null
    private var remoteSet = false
    private val pending = ArrayList<IceCandidate>()
    private var base: DataChannel? = null
    private val opened = ArrayList<ShareDataChannel>()

    init {
        post {
            val servers = iceServers.map { PeerConnection.IceServer.builder(it).createIceServer() }
            val config = PeerConnection.RTCConfiguration(servers).apply {
                sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
                bundlePolicy = PeerConnection.BundlePolicy.MAXBUNDLE
                rtcpMuxPolicy = PeerConnection.RtcpMuxPolicy.REQUIRE
                tcpCandidatePolicy = PeerConnection.TcpCandidatePolicy.DISABLED
                // As ReceiverMedia (A0): gathering once can finish before Android
                // reports the first network, and then no candidate is sent at all.
                continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_CONTINUALLY
            }
            val connection = factory.createPeerConnection(config, Observer()) ?: return@post fail("create peer connection")
            pc = connection
            val streams = listOf("openplay")
            val v = connection.addTransceiver(video, RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.SEND_ONLY, streams))
            limit(v, MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO, setOf("h264", "rtx"))
            v.sender.parameters.let { p ->
                p.degradationPreference = RtpParameters.DegradationPreference.MAINTAIN_RESOLUTION
                p.encodings.forEach { it.maxBitrateBps = maxBitrateKbps.toInt() * 1000 }
                if (!v.sender.setParameters(p)) log("video sender parameters not set")
            }
            // On its own, libwebrtc starts near 300 kbit/s and climbs only while
            // next to nothing is lost: on uneven Wi-Fi the picture stays coarse.
            val max = maxBitrateKbps.toInt()
            connection.setBitrate(ShareMedia.leastKbps(max) * 1000, max * 700, null)
            if (audio != null) {
                val a = connection.addTransceiver(audio, RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.SEND_ONLY, streams))
                limit(a, MediaStreamTrack.MediaType.MEDIA_TYPE_AUDIO, setOf("opus"))
            }
            if (dataChannels) {
                base = connection.createDataChannel(ShareMedia.BASE_CHANNEL_LABEL, DataChannel.Init()) ?: return@post fail("create base data channel")
            }
            connection.createOffer(sdpObserver("create offer", ::onOffer), MediaConstraints())
        }
    }

    private fun limit(t: RtpTransceiver, type: MediaStreamTrack.MediaType, allowed: Set<String>) {
        val codecs = factory.getRtpSenderCapabilities(type).codecs.filter { it.name.lowercase() in allowed }
        // H.264 first, so packetization-mode 1 at 42e01f is what the answer picks.
        val result = t.setCodecPreferences(codecs.sortedBy { if (it.name.equals("rtx", true)) 1 else 0 })
        if (result.isError) log("codec preferences not set for ${type.name}")
    }

    private fun onOffer(offer: SessionDescription?) {
        val connection = pc ?: return
        val sdp = offer?.description ?: return fail("empty offer")
        if (!sdp.contains("H264/90000")) return fail("offer has no H.264")
        if (sdp.toByteArray().size > MAX_SDP_BYTES) return fail("offer over 16 KiB")
        connection.setLocalDescription(
            sdpObserver("set offer") {
                log("offer sent, ${sdp.length} bytes")
                signaling(SignalingMessage.SdpOffer(sdp))
            },
            SessionDescription(SessionDescription.Type.OFFER, sdp),
        )
    }

    /** A message for the media from the receiver: its answer, a candidate, or a bitrate hint. */
    fun onSignaling(message: SignalingMessage) = post {
        val connection = pc ?: return@post
        when (message) {
            is SignalingMessage.SdpAnswer -> {
                if (remoteSet) return@post log("ignoring a second answer")
                connection.setRemoteDescription(
                    sdpObserver("set answer") {
                        remoteSet = true
                        log("answer applied, ${message.sdp.length} bytes")
                        pending.forEach(::add)
                        pending.clear()
                    },
                    SessionDescription(SessionDescription.Type.ANSWER, message.sdp),
                )
            }
            is SignalingMessage.IceCandidate -> {
                if (message.candidate.isEmpty()) return@post
                val c = IceCandidate(message.sdpMid ?: "", (message.sdpMlineIndex ?: 0u).toInt(), message.candidate)
                if (remoteSet) add(c) else pending += c
            }
            is SignalingMessage.BitrateHint -> connection.senders.firstOrNull { it.track()?.kind() == MediaStreamTrack.VIDEO_TRACK_KIND }?.let { s ->
                val p = s.parameters
                p.encodings.forEach { it.maxBitrateBps = message.targetKbps.toInt() * 1000 }
                s.setParameters(p)
                connection.setBitrate(ShareMedia.leastKbps(message.targetKbps.toInt()) * 1000, null, null)
                log("bitrate hint ${message.targetKbps} kbit/s")
            }
            else -> {}
        }
    }

    /**
     * Opens the data channel labelled [label] (an ability the computer just
     * granted), reliable and ordered. Its messages and its closing reach
     * [owner]. Null without data channels, after [close], or on failure.
     */
    fun openChannel(label: String, owner: Executor, onClosed: (ShareDataChannel) -> Unit): ShareDataChannel? {
        if (!dataChannels || closed.get()) return null
        return try {
            thread.submit<ShareDataChannel?> {
                val rtc = pc?.createDataChannel(label, DataChannel.Init()) ?: return@submit null
                ShareDataChannel(rtc, owner, onClosed).also { opened += it }
            }.get()
        } catch (e: Exception) {
            log("data channel not opened: ${e.javaClass.simpleName}")
            null
        }
    }

    private fun add(c: IceCandidate) {
        if (pc?.addIceCandidate(c) != true) log("remote candidate not added")
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        try {
            thread.submit {
                opened.forEach { it.close() }
                opened.clear()
                base?.let {
                    it.close()
                    it.dispose()
                }
                base = null
                pc?.dispose()
                pc = null
            }.get()
        } catch (e: Exception) {
            log("peer close: ${e.javaClass.simpleName}")
        }
        thread.shutdown()
    }

    private fun fail(reason: String) {
        if (!failed.compareAndSet(false, true)) return
        log("media failed: $reason")
        listener.onFailed(reason)
    }

    private fun post(action: () -> Unit) {
        if (closed.get()) return
        try {
            thread.execute {
                if (closed.get()) return@execute
                try {
                    action()
                } catch (e: RuntimeException) {
                    fail("${e.javaClass.simpleName} in media step")
                }
            }
        } catch (_: RejectedExecutionException) {
        }
    }

    private fun sdpObserver(step: String, onSuccess: (SessionDescription?) -> Unit) = object : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription?) = post { onSuccess(description) }

        override fun onSetSuccess() = post { onSuccess(null) }

        override fun onCreateFailure(error: String?) = post { fail(step) }

        override fun onSetFailure(error: String?) = post { fail(step) }
    }

    private inner class Observer : PeerConnection.Observer {
        override fun onIceCandidate(candidate: IceCandidate) = post {
            val index = candidate.sdpMLineIndex
            if (index < 0 || index.toUInt() > MAX_MLINE_INDEX || candidate.sdp.toByteArray().size > MAX_CANDIDATE_BYTES) {
                log("local candidate dropped: outside the wire limits")
                return@post
            }
            signaling(SignalingMessage.IceCandidate(candidate.sdp, candidate.sdpMid, index.toUInt()))
        }

        override fun onConnectionChange(state: PeerConnection.PeerConnectionState) = post {
            log("connection $state")
            when (state) {
                PeerConnection.PeerConnectionState.CONNECTED -> listener.onConnected()
                PeerConnection.PeerConnectionState.FAILED -> fail("connection failed")
                else -> {}
            }
        }

        override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) {}

        override fun onSignalingChange(state: PeerConnection.SignalingState) {}

        override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) {}

        override fun onIceConnectionReceivingChange(receiving: Boolean) {}

        override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) {}

        override fun onAddStream(stream: MediaStream) {}

        override fun onRemoveStream(stream: MediaStream) {}

        override fun onDataChannel(channel: DataChannel) {}

        override fun onRenegotiationNeeded() {}

        override fun onAddTrack(receiver: RtpReceiver, streams: Array<out MediaStream>) {}
    }
}
