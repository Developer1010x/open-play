package org.openplay.core.media

import android.os.SystemClock
import java.io.Closeable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import org.openplay.core.protocol.MAX_CANDIDATE_BYTES
import org.openplay.core.protocol.MAX_MLINE_INDEX
import org.openplay.core.protocol.SdpCodecs
import org.openplay.core.protocol.SignalingMessage
import org.webrtc.AudioTrack
import org.webrtc.AudioTrackSink
import org.webrtc.DataChannel
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.MediaStreamTrack
import org.webrtc.PeerConnection
import org.webrtc.RtpReceiver
import org.webrtc.RtpTransceiver
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.VideoFrame
import org.webrtc.VideoSink
import org.webrtc.VideoTrack

/**
 * The media half of one admitted sender: the answering side of the sender's
 * `webrtcbin` offer (`crates/apps/openplay-receiver/src/net/session.rs` does the
 * same with `ReceiverPipeline` and `Role::Answerer`).
 *
 * Feed it what `ReceiverSession.onSessionMessage` hands over for this sender
 * ([onSessionMessage]); it answers through [signaling]: one `sdp_answer`, then
 * `ice_candidate`s (with `sdp_mline_index`, which is what the sender reads) and
 * `ice_complete`. Remote candidates that come before the offer is applied are
 * held and added after it, as `webrtcbin` trickles from the start.
 *
 * The answer is held to H.264 (and its `rtx`) for video and Opus for sound, by
 * codec preferences on each transceiver, and then checked with
 * [SdpCodecs.answerProblem] before it is applied or sent: an answer that fails is
 * never sent, and the media fails instead.
 *
 * No STUN or TURN server: host candidates only, as on the computer (LAN casts
 * must not tell a third party a cast is happening). The one exception is a sender
 * that came through a Reach relay, with a STUN server the user typed
 * ([iceServers], from `ReachReceiver.iceServers`).
 *
 * Data channels (#195-#197): the sender's base channel (`openplay`) is kept and
 * carries nothing; any other channel is kept only if [acceptChannel] says yes
 * for its label at the moment it opens (the app answers from the live grant),
 * only one per label at a time, and only with a valid label; every other one is
 * closed, as `accept_data_channels` in openplay-pipeline does. A kept channel
 * goes to [Listener.onDataChannel] as a [WebRtcDataChannel] whose messages are
 * handed to [channelThread]. [close] frees every channel before the connection.
 *
 * Sound plays through libwebrtc by itself. [setAudioSink] additionally hands the
 * decoded sound to one listener (live captions); without one it goes nowhere else.
 *
 * Everything runs on one thread of its own, so callers may call from any thread.
 * Logs ([log]) carry states and sizes, never SDP, candidates, addresses, labels
 * of refused channels or message contents.
 */
class ReceiverMedia(
    private val engine: MediaEngine,
    private val signaling: (SignalingMessage) -> Unit,
    private val video: VideoSink,
    private val listener: Listener = object : Listener {},
    private val log: (String) -> Unit = {},
    /** Whether to keep a channel the sender opens with this (valid) label. Any thread; answer quickly. */
    private val acceptChannel: (String) -> Boolean = { false },
    /** Where a kept channel's messages and close are delivered: the thread that owns its driver. */
    private val channelThread: Executor? = null,
    /** STUN servers as libwebrtc takes them. Empty for every cast on this network. */
    private val iceServers: List<String> = emptyList(),
) : Closeable {
    /** What the screen may want to know. Called on the media thread. */
    interface Listener {
        fun onConnected() {}

        /** The first decoded frame reached the sink, [msSinceOffer] after the offer arrived. */
        fun onFirstFrame(msSinceOffer: Long, width: Int, height: Int) {}

        /** The media cannot go on. [reason] names a step, never content. */
        fun onFailed(reason: String) {}

        fun onDisconnected() {}

        /** The offer has a sound track. */
        fun onSoundTrack() {}

        /** The sender opened a channel and [acceptChannel] kept it. Called on the media thread. */
        fun onDataChannel(channel: WebRtcDataChannel) {}
    }

    private val thread = Executors.newSingleThreadExecutor { r -> Thread(r, "openplay-media").apply { isDaemon = true } }
    private val closed = AtomicBoolean(false)
    private val failed = AtomicBoolean(false)
    private var connection: PeerConnection? = null
    private var remoteSet = false
    private val pending = ArrayList<IceCandidate>()
    private val offerAt = AtomicLong(0)
    private val frames = AtomicLong(0)
    private var videoTrack: VideoTrack? = null
    private var audioTrack: AudioTrack? = null
    private var audioSink: AudioTrackSink? = null

    /** Whether the cast has a sound track. Any thread. */
    @Volatile
    var hasSound = false
        private set
    private var lastStats: MediaStats? = null
    private var lastStatsAt = 0L
    private var localCandidates = 0

    /** Every channel kept, by label, while it is open; freed in [close]. */
    private val channels = ConcurrentHashMap<String, WebRtcDataChannel>()

    /** Channels refused or no longer open, kept only to be freed in [close]. */
    private val spent = java.util.Collections.synchronizedList(ArrayList<org.webrtc.DataChannel>())

    /** Frames handed to [video] so far. Any thread. */
    val framesRendered: Long get() = frames.get()

    private val countingSink = VideoSink { frame: VideoFrame ->
        if (frames.incrementAndGet() == 1L) {
            val ms = SystemClock.elapsedRealtime() - offerAt.get()
            val (w, h) = frame.rotatedWidth to frame.rotatedHeight
            post { listener.onFirstFrame(ms, w, h) }
        }
        video.onFrame(frame)
    }

    /**
     * A message from the admitted sender that is not the gate's: SDP, ICE, or
     * something this class does not handle (ignored).
     */
    fun onSessionMessage(message: SignalingMessage) = post {
        when (message) {
            is SignalingMessage.SdpOffer -> onOffer(message.sdp)
            is SignalingMessage.IceCandidate -> onRemoteCandidate(message)
            is SignalingMessage.IceComplete -> log("remote ICE gathering complete")
            else -> {}
        }
    }

    /**
     * Also hands the cast's decoded sound to [sink], or to nobody when `null`. The
     * sink is called on libwebrtc's audio thread, on the way to the speaker: it
     * must copy what it needs and return at once, and must not throw.
     */
    fun setAudioSink(sink: AudioTrackSink?) = post {
        audioSink?.let { audioTrack?.removeSink(it) }
        audioSink = sink
        sink?.let { attach(it) }
    }

    /** A tap that cannot be attached costs the captions, never the cast. */
    private fun attach(sink: AudioTrackSink) {
        runCatching { audioTrack?.addSink(sink) }.onFailure { log("sound tap: ${it.javaClass.simpleName}") }
    }

    /** The current numbers, on the media thread. Nothing is delivered before an offer. */
    fun stats(callback: (MediaStats) -> Unit) = post {
        val pc = connection ?: return@post
        pc.getStats { report ->
            post {
                val now = SystemClock.elapsedRealtime()
                val interval = if (lastStatsAt == 0L) 0.0 else (now - lastStatsAt) / 1000.0
                val stats = MediaStats.from(report, lastStats, interval)
                lastStats = stats
                lastStatsAt = now
                callback(stats)
            }
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        try {
            thread.submit {
                // Channels first: libwebrtc's objects must go before their connection.
                channels.values.toList().forEach { it.dispose() }
                channels.clear()
                synchronized(spent) {
                    spent.forEach { runCatching { it.dispose() } }
                    spent.clear()
                }
                videoTrack?.removeSink(countingSink)
                videoTrack = null
                audioSink?.let { audioTrack?.removeSink(it) }
                audioSink = null
                audioTrack = null
                connection?.dispose()
                connection = null
            }.get()
        } catch (e: Exception) {
            log("media close: ${e.javaClass.simpleName}")
        }
        thread.shutdown()
    }

    private fun onOffer(sdp: String) {
        if (connection != null) {
            // The sender negotiates once; a second offer is not something it does.
            fail("second offer")
            return
        }
        offerAt.set(SystemClock.elapsedRealtime())
        log("offer received, ${sdp.length} bytes")
        val servers = iceServers.map { PeerConnection.IceServer.builder(it).createIceServer() }
        val config = PeerConnection.RTCConfiguration(servers).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
            bundlePolicy = PeerConnection.BundlePolicy.MAXBUNDLE
            rtcpMuxPolicy = PeerConnection.RtcpMuxPolicy.REQUIRE
            tcpCandidatePolicy = PeerConnection.TcpCandidatePolicy.DISABLED
            // Not GATHER_ONCE: libwebrtc learns the device's networks from Android's
            // NetworkMonitor, which starts with the first connection; gathering once
            // finished before the first network arrived and sent no candidate at all
            // (emulator, A0). Continual gathering sends each as it comes. The sender
            // only logs `ice_complete`, so not sending it costs nothing.
            continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_CONTINUALLY
        }
        val pc = engine.factory.createPeerConnection(config, Observer())
        if (pc == null) {
            fail("create peer connection")
            return
        }
        connection = pc
        pc.setRemoteDescription(
            sdpObserver("set offer") {
                remoteSet = true
                pending.forEach { add(pc, it) }
                pending.clear()
                limitCodecs(pc)
                pc.createAnswer(sdpObserver("create answer", ::onAnswer), MediaConstraints())
            },
            SessionDescription(SessionDescription.Type.OFFER, SdpCodecs.offerForLibwebrtc(sdp)),
        )
    }

    private fun onAnswer(answer: SessionDescription?) {
        val pc = connection ?: return
        val sdp = answer?.description ?: return fail("empty answer")
        SdpCodecs.answerProblem(sdp)?.let { return fail("answer refused: $it") }
        pc.setLocalDescription(
            sdpObserver("set answer") {
                log("answer sent, ${sdp.length} bytes")
                signaling(SignalingMessage.SdpAnswer(sdp))
            },
            SessionDescription(SessionDescription.Type.ANSWER, sdp),
        )
    }

    /** H.264 (and its rtx) for video, Opus for sound; nothing else may be answered. */
    private fun limitCodecs(pc: PeerConnection) {
        for (transceiver in pc.transceivers) {
            val (type, allowed) = when (transceiver.mediaType) {
                MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO -> MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO to setOf("h264", "rtx")
                MediaStreamTrack.MediaType.MEDIA_TYPE_AUDIO -> MediaStreamTrack.MediaType.MEDIA_TYPE_AUDIO to setOf("opus")
                else -> continue
            }
            val codecs = engine.factory.getRtpReceiverCapabilities(type).codecs.filter { it.name.lowercase() in allowed }
            val result = transceiver.setCodecPreferences(codecs)
            if (result.isError) log("codec preferences not set for ${type.name}")
        }
    }

    private fun onRemoteCandidate(message: SignalingMessage.IceCandidate) {
        // The sender's end-of-candidates comes as ice_complete; an empty line adds nothing.
        if (message.candidate.isEmpty()) return
        val index = (message.sdpMlineIndex ?: 0u).toInt()
        // An empty mid makes libwebrtc go by the line index, which is what the sender gives.
        val candidate = IceCandidate(message.sdpMid ?: "", index, message.candidate)
        val pc = connection
        if (pc == null || !remoteSet) pending += candidate else add(pc, candidate)
    }

    private fun add(pc: PeerConnection, candidate: IceCandidate) {
        if (!pc.addIceCandidate(candidate)) log("remote candidate not added")
    }

    private fun onLocalCandidate(candidate: IceCandidate) {
        val index = candidate.sdpMLineIndex
        if (index < 0 || index.toUInt() > MAX_MLINE_INDEX || candidate.sdp.toByteArray().size > MAX_CANDIDATE_BYTES) {
            log("local candidate dropped: outside the wire limits")
            return
        }
        localCandidates++
        signaling(SignalingMessage.IceCandidate(candidate.sdp, candidate.sdpMid, index.toUInt()))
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
            // Closed.
        }
    }

    private fun sdpObserver(step: String, onSuccess: (SessionDescription?) -> Unit) = object : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription?) = post { onSuccess(description) }

        override fun onSetSuccess() = post { onSuccess(null) }

        // libwebrtc's text describes the SDP's problem, not its content; still, keep only the step.
        override fun onCreateFailure(error: String?) = post { fail(step) }

        override fun onSetFailure(error: String?) = post { fail(step) }
    }

    private inner class Observer : PeerConnection.Observer {
        override fun onIceCandidate(candidate: IceCandidate) = post { onLocalCandidate(candidate) }

        override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) {
            if (state == PeerConnection.IceGatheringState.COMPLETE) {
                post {
                    log("local ICE gathering complete, $localCandidates candidates sent")
                    signaling(SignalingMessage.IceComplete)
                }
            }
        }

        override fun onConnectionChange(state: PeerConnection.PeerConnectionState) = post {
            log("connection $state")
            when (state) {
                PeerConnection.PeerConnectionState.CONNECTED -> listener.onConnected()
                PeerConnection.PeerConnectionState.DISCONNECTED -> listener.onDisconnected()
                PeerConnection.PeerConnectionState.FAILED -> fail("connection failed")
                else -> {}
            }
        }

        override fun onTrack(transceiver: RtpTransceiver) {
            val track = transceiver.receiver.track()
            if (track is VideoTrack) {
                post {
                    videoTrack = track
                    track.addSink(countingSink)
                }
            } else if (track is AudioTrack) {
                post {
                    audioTrack = track
                    audioSink?.let { attach(it) }
                    hasSound = true
                    listener.onSoundTrack()
                }
            }
        }

        override fun onSignalingChange(state: PeerConnection.SignalingState) {}

        override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) {}

        override fun onIceConnectionReceivingChange(receiving: Boolean) {}

        override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) {}

        override fun onAddStream(stream: MediaStream) {}

        override fun onRemoveStream(stream: MediaStream) {}

        // On libwebrtc's signaling thread. The label is the sender's text: never logged.
        override fun onDataChannel(channel: DataChannel) {
            if (closed.get()) {
                channel.close()
                spent += channel
                return
            }
            val label = channel.label()
            val kept = WebRtcDataChannel.validLabel(label) && !channels.containsKey(label) &&
                (label == WebRtcDataChannel.BASE_CHANNEL_LABEL || runCatching { acceptChannel(label) }.getOrDefault(false))
            if (!kept) {
                log("data channel refused, label ${label.length} bytes")
                channel.close()
                spent += channel
                return
            }
            val deliver = channelThread ?: Executor { r -> post { r.run() } }
            val wrapped = WebRtcDataChannel(channel, label, deliver, log) { gone ->
                channels.remove(label, gone)
            }
            channels[label] = wrapped
            channel.registerObserver(wrapped.observer)
            if (label == WebRtcDataChannel.BASE_CHANNEL_LABEL) {
                // Carries nothing; held so the connection keeps its data section.
                wrapped.setOnMessageDiscarding()
                return
            }
            log("data channel kept")
            post { listener.onDataChannel(wrapped) }
        }

        override fun onRenegotiationNeeded() {}

        override fun onAddTrack(receiver: RtpReceiver, streams: Array<out MediaStream>) {}
    }
}
