package org.openplay.app.share

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import org.openplay.app.notices.Notices
import org.openplay.app.receive.links.AndroidLinks
import org.openplay.core.abilities.Ability
import org.openplay.core.camera.CameraCapture
import org.openplay.core.camera.CameraChannel
import org.openplay.core.camera.CameraShare
import org.openplay.core.camera.CameraWire
import org.openplay.core.camera.Frame
import org.openplay.core.camera.StreamParams
import org.openplay.core.input.AuthenticatedGranted
import org.openplay.core.input.ContentRect
import org.openplay.core.input.InputChannel
import org.openplay.core.input.InputWire
import org.openplay.core.input.Touch
import org.openplay.core.input.TouchControl
import org.openplay.core.links.DataChannel
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.notices.NoticeWire
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.sender.AbilityClient
import org.openplay.core.sender.PickUpShare

/**
 * Touch control (#199), Camera Link (#191), Notice Sync (#198) and Pick Up
 * (#197) during one share: the phone asks the computer with the v3 `ability` message, and opens
 * the ability's data channel on the share's peer connection only after the
 * computer granted it ([AbilityClient]). A deny, the computer's stop, the
 * channel closing, the page being left and the share ending each close it.
 *
 * Everything runs on one thread of its own ([thread]); the pages and the
 * share's signaling loop post to it. A 16 ms timer drives the channels'
 * heartbeats, queues and watchdogs. Logs name steps and kinds, never an
 * event, a frame, a notification or a link.
 */
class ShareAbilities(
    context: Context,
    dataChannels: Boolean,
    signaling: (SignalingMessage) -> Boolean,
    private val peer: SenderPeer,
    private val log: (String) -> Unit,
    /** The share goes through a relay: the Pick Up pages say "over the internet". */
    viaRelay: Boolean,
) {
    private val app = context.applicationContext
    private val thread: ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "openplay-abilities").apply { isDaemon = true } }

    private val client = AbilityClient(
        dataChannels = dataChannels,
        kinds = setOf(InputWire.LABEL, CameraWire.LABEL, NoticeWire.LABEL, PickUpShare.KIND),
        send = signaling,
        open = { label -> peer.openChannel(label, thread) { ch -> closedUnder(ch) } },
        listener = object : AbilityClient.Listener {
            override fun onOpen(kind: String, channel: DataChannel) = opened(kind, channel)

            override fun onDenied(kind: String, reason: AbilityDenyReason) = denied(kind, reason)

            override fun onEnded(kind: String, byComputer: Boolean) = ended(kind, byComputer)
        },
        closeAfterComputer = { kind, channel ->
            if (kind == PickUpShare.KIND) {
                thread.schedule({ guarded { channel.close() } }, PickUpShare.ENDING_WAIT_MS, TimeUnit.MILLISECONDS)
            } else {
                channel.close()
            }
        },
    )

    private val pickUp: PickUpShare = PickUpShare(
        clock = { now() },
        opener = AndroidLinks.platform(app, log).opener,
        ask = { ask(PickUpShare.KIND) },
        giveUp = { client.stop(PickUpShare.KIND) },
        onChange = { view -> AbilitiesState.update { it.copy(links = view) } },
    )

    private class TouchRun(val channel: InputChannel, val control: TouchControl)

    private class CameraRun(val share: CameraShare, var channel: CameraChannel? = null)

    private var touch: TouchRun? = null
    private var pad: ContentRect = ContentRect(0.0, 0.0, 1000.0, 1000.0)
    private var camera: CameraRun? = null

    /** The capture of the current webcam ask, closed by [end] even if the thread is stuck. */
    @Volatile
    private var liveCapture: CameraCapture? = null
    private var noticesOpen: DataChannel? = null

    init {
        AbilitiesState.publish(AbilitiesState.View(available = dataChannels, viaRelay = viaRelay))
        thread.scheduleWithFixedDelay({ guarded(::tick) }, TICK_MS, TICK_MS, TimeUnit.MILLISECONDS)
    }

    // ── From the share's signaling loop ──────────────────────────────────────

    /** An `ability` message from the computer, handed to the [AbilityClient] on the abilities thread. */
    fun onSignaling(message: AbilityMessage) = post { client.onMessage(message) }

    /** The share is over: every channel closes, the camera too, nothing more is sent. */
    fun end() {
        try {
            thread.submit {
                client.end()
                AbilitiesState.publish(AbilitiesState.View())
            }.get(2, TimeUnit.SECONDS)
        } catch (e: Exception) {
            log("abilities end: ${e.javaClass.simpleName}")
        }
        thread.shutdownNow()
        // Whatever happened above, the camera does not outlive the share.
        liveCapture?.close()
        liveCapture = null
    }

    // ── From the pages (any thread) ──────────────────────────────────────────

    /** "Ask to control": asks the computer for touch control. */
    fun askInput() = post { ask(InputWire.LABEL) }

    /** Stops touch control. */
    fun stopInput() = post { client.stop(InputWire.LABEL) }

    /** One touch on the pad, passed to touch control while it is on. */
    fun touch(t: Touch) = post { touch?.control?.onTouch(t, now()) }

    /** One key press or release, passed to touch control while it is on. */
    fun key(code: Int, pressed: Boolean) = post { touch?.control?.onKey(code, pressed, now()) }

    /** The touchpad's size in view pixels: the whole pad is the computer's screen. */
    fun padSize(width: Int, height: Int) = post {
        if (width <= 0 || height <= 0) return@post
        pad = ContentRect(0.0, 0.0, width.toDouble(), height.toDouble())
        touch?.control?.layoutChanged(pad, now())
    }

    /** "Use as webcam": announce [params], ask the computer, open [capture] only after it says started. */
    fun askCamera(params: StreamParams, capture: CameraCapture) = post {
        if (camera != null) return@post
        liveCapture = capture
        val share = CameraShare(capture)
        if (!share.request(params)) return@post
        camera = CameraRun(share)
        if (ask(CameraWire.LABEL) != AbilityClient.AskResult.SENT) {
            share.onAnswer(false)
            camera = null
        }
    }

    /** Stops the webcam: its channel, the phone's end of the share of the camera, and the ability. */
    fun stopCamera() = post {
        camera?.channel?.stop()
        camera?.share?.stop()
        client.stop(CameraWire.LABEL)
        camera = null
        publishCamera()
    }

    /** One access unit from the encoder, in Annex B. */
    fun cameraFrame(bytes: ByteArray) = post {
        val run = camera ?: return@post
        run.channel?.onEncodedFrame(Frame(bytes))
        run.channel?.pump()
        publishCamera()
    }

    /** The camera or its encoder failed while streaming. */
    fun cameraFailed() = post {
        val run = camera ?: return@post
        run.share.onCaptureFailed()
        run.channel?.stop()
        client.stop(CameraWire.LABEL)
        camera = null
        note("The camera stopped working")
    }

    /** Asks the computer for Notice Sync. */
    fun askNotices() = post { ask(NoticeWire.LABEL) }

    /** Stops Notice Sync. */
    fun stopNotices() = post { client.stop(NoticeWire.LABEL) }

    /** "Pick Up": asks the computer to send links both ways. */
    fun askLinks() = post { pickUp.start() }

    /** Cancels the request, or stops Pick Up. */
    fun stopLinks() = post { pickUp.stop() }

    /** "Send link" was pressed with [typed] in the box. */
    fun sendLink(typed: String) = post { pickUp.send(typed) }

    /** Open or Dismiss on the computer's link. */
    fun decideLink(id: LinkPromptId, open: Boolean) = post { pickUp.decide(id, open) }

    // ── On the abilities thread ──────────────────────────────────────────────

    private fun ask(kind: String): AbilityClient.AskResult {
        val r = client.ask(kind)
        log("ability $kind: ask ${r.name.lowercase()}")
        when (r) {
            AbilityClient.AskResult.SENT -> AbilitiesState.set(kind, AbilitiesState.Phase.ASKING, "Waiting for the computer to allow it...")
            AbilityClient.AskResult.NO_DATA_CHANNELS -> AbilitiesState.set(kind, AbilitiesState.Phase.OFF, "This computer cannot do this (no data channels)")
            AbilityClient.AskResult.ENDED -> AbilitiesState.set(kind, AbilitiesState.Phase.OFF, "Not sharing to a computer")
            else -> {}
        }
        return r
    }

    private fun opened(kind: String, channel: DataChannel) {
        log("ability $kind: granted, channel opened")
        val now = now()
        when (kind) {
            PickUpShare.KIND -> pickUp.opened(channel)
            InputWire.LABEL -> {
                val input = InputChannel(channel, now) { post { client.channelClosed(kind, channel) } }
                val control = TouchControl(input, pad)
                val granted = AuthenticatedGranted.of(Ability.INPUT, proofVerified = true)
                // The share exists only after the computer's proof was checked
                // (SenderHandshake): that is what makes the grant authenticated.
                if (granted == null || control.arm(granted) != null || control.start(now) != null) {
                    client.stop(kind)
                    return
                }
                touch = TouchRun(input, control)
                AbilitiesState.set(kind, AbilitiesState.Phase.ON, "Controlling the computer")
            }
            CameraWire.LABEL -> {
                val run = camera
                if (run == null || !run.share.onAnswer(true)) {
                    client.stop(kind)
                    return
                }
                val cc = CameraChannel(channel, run.share, ::now) { code ->
                    post {
                        if (camera === run) {
                            camera = null
                            client.stop(kind)
                            note(if (code != null) "The computer stopped the webcam" else "The webcam stopped")
                            publishCamera()
                        }
                    }
                }
                run.channel = cc
                if (!cc.attach()) {
                    client.stop(kind)
                    return
                }
                AbilitiesState.set(kind, AbilitiesState.Phase.ASKING, "Allowed. Starting the camera...")
            }
            NoticeWire.LABEL -> {
                noticesOpen = channel
                Notices.relay(app).attachChannel(channel) { post { client.channelClosed(kind, channel) } }
                AbilitiesState.set(kind, AbilitiesState.Phase.ON, "Sending notifications of the apps you chose")
            }
        }
    }

    private fun denied(kind: String, reason: AbilityDenyReason) {
        log("ability $kind: denied (${reason.wire})")
        if (kind == PickUpShare.KIND) return pickUp.denied(reason)
        if (kind == CameraWire.LABEL) {
            camera?.share?.onAnswer(false)
            camera = null
        }
        val text = when (reason) {
            AbilityDenyReason.DENIED -> "The computer said no"
            AbilityDenyReason.BUSY -> "The computer is busy with another question. Try again shortly."
            AbilityDenyReason.UNSUPPORTED -> "The computer cannot do this"
            AbilityDenyReason.OTHER -> "The computer did not allow it"
        }
        AbilitiesState.set(kind, AbilitiesState.Phase.OFF, text)
    }

    /** Called before the channel is closed, so a last release can still go. */
    private fun ended(kind: String, byComputer: Boolean) {
        log("ability $kind: ended${if (byComputer) " by the computer" else ""}")
        if (kind == PickUpShare.KIND) return pickUp.ended(byComputer)
        when (kind) {
            InputWire.LABEL -> touch?.let { run ->
                touch = null
                if (run.channel.closed) {
                    run.control.channelLost()
                } else {
                    // Every exit releases: what this phone sent as down, then all.
                    if (byComputer) run.control.revoked() else run.control.stop()
                    run.channel.sendReleaseAll()
                    run.channel.tick(now())
                    run.channel.close()
                }
            }
            CameraWire.LABEL -> camera?.let { run ->
                camera = null
                if (byComputer) run.share.onRevoked() else run.share.onSessionEnded()
                run.channel?.stop()
            }
            NoticeWire.LABEL -> {
                noticesOpen = null
                Notices.relay(app).detach()
            }
        }
        AbilitiesState.set(kind, AbilitiesState.Phase.OFF, if (byComputer) "Stopped by the computer" else "")
        if (kind == CameraWire.LABEL) publishCamera()
    }

    private fun closedUnder(channel: ShareDataChannel) {
        client.channelClosed(channel.label, channel)
    }

    private fun tick() {
        val now = now()
        touch?.let { run ->
            run.control.tick(now)
            run.channel.tick(now)
        }
        camera?.channel?.pump()
        pickUp.tick()
        if (noticesOpen != null) Notices.relay(app).flushChannel()
    }

    private fun publishCamera() {
        val on = camera?.share?.isCameraOn == true
        AbilitiesState.cameraOn(on)
        if (on && AbilitiesState.view.camera != AbilitiesState.Phase.ON) {
            AbilitiesState.set(CameraWire.LABEL, AbilitiesState.Phase.ON, "The camera is on: the computer sees it")
        }
    }

    private fun note(text: String) = AbilitiesState.update { it.copy(note = text) }

    private fun now(): Long = SystemClock.elapsedRealtime()

    private fun post(action: () -> Unit) {
        try {
            thread.execute { guarded(action) }
        } catch (_: RejectedExecutionException) {
        }
    }

    private fun guarded(action: () -> Unit) {
        try {
            action()
        } catch (e: RuntimeException) {
            log("abilities: ${e.javaClass.simpleName}")
        }
    }

    companion object {
        const val TICK_MS = 16L

        /** The running share's abilities, or null when nothing is shared. */
        @Volatile
        var current: ShareAbilities? = null
            internal set
    }
}

/**
 * What the pages show about the abilities. Main-thread listeners, like
 * [ShareState]. Holds no event, frame or notification; a link from the computer
 * is in it, in memory only, while it waits for Open or Dismiss.
 */
object AbilitiesState {
    /** An ability is off, asked for and waiting for the computer, or on. */
    enum class Phase { OFF, ASKING, ON }

    /** What the pages draw: each ability's phase and its line of text. */
    data class View(
        /** A share is running and its computer carries data channels. */
        val available: Boolean = false,
        val input: Phase = Phase.OFF,
        val camera: Phase = Phase.OFF,
        val notices: Phase = Phase.OFF,
        val inputText: String = "",
        val cameraText: String = "",
        val noticesText: String = "",
        /** The camera is open: the page must show it. */
        val cameraOn: Boolean = false,
        val note: String? = null,
        /** Pick Up with the computer. */
        val links: PickUpShare.View = PickUpShare.View(),
        /** The share goes through a relay. */
        val viaRelay: Boolean = false,
    )

    private val main = Handler(Looper.getMainLooper())
    private val listeners = mutableListOf<(View) -> Unit>()

    @Volatile
    var view = View()
        private set

    /** Adds [listener] and tells it the current view. */
    fun observe(listener: (View) -> Unit) {
        listeners += listener
        listener(view)
    }

    /** Removes a listener added with [observe]. */
    fun unobserve(listener: (View) -> Unit) {
        listeners -= listener
    }

    @Synchronized
    internal fun publish(next: View) {
        view = next
        main.post { listeners.toList().forEach { it(next) } }
    }

    @Synchronized
    internal fun update(change: (View) -> View) = publish(change(view))

    internal fun set(kind: String, phase: Phase, text: String) = update {
        when (kind) {
            InputWire.LABEL -> it.copy(input = phase, inputText = text)
            CameraWire.LABEL -> it.copy(camera = phase, cameraText = text)
            NoticeWire.LABEL -> it.copy(notices = phase, noticesText = text)
            else -> it
        }
    }

    internal fun cameraOn(on: Boolean) = update { it.copy(cameraOn = on) }
}
