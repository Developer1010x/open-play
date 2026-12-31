package org.openplay.app.receive

import android.content.Context
import android.hardware.display.DisplayManager
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.view.Display
import java.io.File
import java.io.IOException
import java.net.BindException
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import org.openplay.app.receive.links.AndroidLinks
import org.openplay.app.receive.links.LinksHub
import org.openplay.app.receive.links.LinksView
import org.openplay.app.receive.links.ReceivedFiles
import org.openplay.core.abilities.Ability
import org.openplay.core.crypto.JniPairingEngine
import org.openplay.core.crypto.PairedSendersFile
import org.openplay.core.crypto.Pairing
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.media.MediaEngine
import org.openplay.core.media.MediaStats
import org.openplay.core.media.ReceiverMedia
import org.openplay.core.media.WebRtcDataChannel
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ReceiverSession
import org.openplay.core.net.ReceiverTxt
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.reach.ReachReceiver
import org.openplay.core.reach.ReachSettings
import org.openplay.core.reach.ReachView
import org.openplay.core.reach.ReachWording
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.BitrateController
import org.openplay.core.protocol.BitrateHintReason
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.GateTransport
import org.openplay.core.protocol.MAX_SCREEN_SIDE
import org.openplay.core.protocol.MIN_SCREEN_SIDE
import org.openplay.core.protocol.NetworkSample
import org.openplay.core.protocol.PromptId
import org.openplay.core.protocol.Resolution
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName
import org.openplay.core.protocol.maxKbps
import org.webrtc.AudioTrackSink
import org.webrtc.EglBase
import org.webrtc.VideoFrame
import org.webrtc.VideoSink

/**
 * The OpenPlay receiver of the app, one per process: the identity in app-private
 * storage, then the TLS signaling server, then mDNS with that fingerprint and
 * port (the order in [org.openplay.core.net.ReceiverAdvertiser]). Allow and the
 * code are the [Gate]'s, with the real `pairing.rs` through [JniPairingEngine];
 * this class adds no way in and no timer.
 *
 * It runs while the activity lives, in the app's process, with no foreground
 * service: the board build may not have one (verifyBoard*NoCapture), and
 * receiving needs none while the screen is on.
 *
 * Reach (#200, EXPERIMENTAL): [reachOn] parks at a relay the person typed, for
 * senders from other networks, who meet the same gate. Off at every start and
 * with [stop]; nothing about it is written to disk or logged.
 *
 * Media (#188): a sender let in gets a `ReceiverMedia` ([CastSessions] decides
 * when it is made and freed); its SDP and ICE go there, the answer and the
 * receiver's candidates go back through the server, and decoded frames go to
 * [VideoOut], which the screen points at its view. libwebrtc's engine lives only
 * while a cast does. Numbers (fps, decode time, bitrate) are logged once a
 * second while a cast is up; never SDP, candidates, addresses or frames.
 *
 * Quick Send, Shared Clipboard and Pick Up (#195-#197): the gate says
 * `data_channels: true` and hands ability messages of admitted senders to a
 * [LinksHub] on a thread of its own, which owns core-abilities' prompt and
 * core-links' drivers; each `ReceiverMedia` keeps a sender's channel only while
 * the hub says its grant stands.
 */
object ReceiverController {
    private const val TAG = "OpenPlay"
    private const val LIBRARY = "libopenplay_crypto_jni.so"

    /** What the screen draws. */
    sealed interface State {
        data object Starting : State

        data class Failed(val reason: String) : State

        data class Running(
            val name: String,
            val port: Int,
            val fingerprint: String,
            val status: GateStatus,
            val admitted: List<Admitted>,
            /** Casts with media, and the GL context their video is decoded in (one per engine). */
            val casts: List<CastSessions.Cast> = emptyList(),
            val egl: EglBase? = null,
            /** Quick Send, Shared Clipboard and Pick Up. */
            val links: LinksView = LinksView(),
            /** The casts that have a sound track. */
            val sounding: Set<ConnectionId> = emptySet(),
            /** Reach: off, or its one-shot ID, or why there is none now. */
            val reach: ReachView = ReachView.Off,
            /** What Reach last has to say: that it is off, or that a cast found no direct way. */
            val reachNote: String? = null,
        ) : State
    }

    private val main = Handler(Looper.getMainLooper())
    private val listeners = LinkedHashSet<(State) -> Unit>()

    @Volatile
    var state: State = State.Starting
        private set

    @Volatile
    private var session: ReceiverSession? = null

    @Volatile
    private var transport: GateTransport? = null
    private var advertiser: NsdReceiverAdvertiser? = null
    private var paired: PairedSendersFile? = null
    private var started = false
    private var casts: CastSessions<MediaEngine>? = null
    private var appContext: Context? = null
    private var focus: AudioFocusRequest? = null

    /** The links thread: every [LinksHub] call runs here, and its 200 ms tick. */
    private var linksThread: ScheduledExecutorService? = null
    private var filesWorker: ExecutorService? = null
    private var links: LinksHub? = null

    @Volatile
    private var linksView = LinksView()
    private var refresh: () -> Unit = {}

    /** Reach's switch, and the thread its network calls run on (never the main thread). */
    @Volatile
    private var reach: ReachReceiver? = null

    @Volatile
    private var reachThread: ExecutorService? = null

    @Volatile
    private var reachNote: String? = null

    /** What was typed for Reach, kept in memory while the app runs and never saved. */
    var reachRelayTyped = ""
    var reachStunTyped = ""

    /**
     * Where decoded frames go: the screen sets [target] to its video view while
     * one is shown. Frames with no view are dropped.
     */
    object VideoOut : VideoSink {
        @Volatile
        var target: VideoSink? = null

        override fun onFrame(frame: VideoFrame) {
            target?.onFrame(frame)
        }
    }

    private fun log(line: String) = Log.i(TAG, line)

    /** Main thread. Adds [listener] and tells it the current state. */
    fun observe(listener: (State) -> Unit) {
        listeners += listener
        listener(state)
    }

    /** Removes a listener added with [observe]. */
    fun unobserve(listener: (State) -> Unit) {
        listeners -= listener
    }

    private fun publish(next: State) {
        state = next
        main.post { listeners.toList().forEach { it(next) } }
    }

    /** Main thread. Starts the receiver once; the slow parts run on a worker thread. */
    fun start(context: Context) {
        if (started) return
        started = true
        val app = context.applicationContext
        Thread({ startBlocking(app) }, "openplay-start").start()
    }

    private fun startBlocking(context: Context) {
        try {
            val library = File(context.applicationInfo.nativeLibraryDir, LIBRARY)
            if (!library.isFile) {
                publish(State.Failed("This build has no pairing library ($LIBRARY). Build it with scripts/android-jni-build."))
                return
            }
            Pairing.load(library)
            val dir = context.filesDir.toPath().resolve("openplay")
            val identity = ReceiverIdentity.loadOrGenerate(dir, ::log)
            val name = displayName(context)
            val events = ArrayBlockingQueue<ServerEvent>(64)
            val server = try {
                SignalingServer.bind(identity.sslContext(), ReceiverTxt.DEFAULT_PORT, events, log = ::log)
            } catch (_: BindException) {
                log("port ${ReceiverTxt.DEFAULT_PORT} is taken, using another")
                SignalingServer.bind(identity.sslContext(), 0, events, log = ::log)
            }
            val store = PairedSendersFile(dir.resolve(PairedSendersFile.FILE_NAME))
            val hub = startLinks(context, server)
            val gateConfig = GateConfig(receiverName = name, dataChannels = true)
            val gate = Gate(
                config = gateConfig,
                engine = JniPairingEngine(),
                remembered = store,
                fingerprint = identity.fingerprint,
                transport = server.transport,
                onFailure = ReceiverSession.failureLog(::log),
                onAbility = { connection, message -> onLinks { hub.onAbility(connection, message) } },
                screen = { screenOf(context) },
            )
            transport = server.transport
            val port = server.port
            lateinit var cs: CastSessions<MediaEngine>
            var reachSwitch: ReachReceiver? = null
            fun running(status: GateStatus, admitted: List<Admitted>) {
                val engine = cs.currentEngine
                val sounding = medias.filterValues { it.hasSound }.keys.toSet()
                publish(
                    State.Running(
                        name, port, identity.fingerprint, status, admitted, cs.casts, engine?.eglBase, linksView,
                        sounding, reachSwitch?.view ?: ReachView.Off, reachNote,
                    ),
                )
            }
            cs = CastSessions(
                openEngine = {
                    log("cast engine made")
                    MediaEngine.create(context)
                },
                // On the main thread after publish(), so the screen lets go of its view first.
                closeEngine = { engine ->
                    main.post {
                        engine.close()
                        log("cast engine closed")
                    }
                },
                openMedia = { engine, sender, events ->
                    val ice = reachSwitch?.iceServers(sender.viaRelay).orEmpty()
                    openMedia(engine, sender.connection, ice, events, server, hub)
                },
                onNoDirect = {
                    reachNote = ReachWording.RECEIVER_NO_DIRECT
                    refresh()
                },
                endSession = { connection -> session?.endSession(connection) },
                schedule = { ms, action ->
                    val r = Runnable(action)
                    main.postDelayed(r, ms)
                    CastSessions.Cancellable { main.removeCallbacks(r) }
                },
                // From the media thread or a timer: the session's own status and senders (any thread).
                onChange = {
                    session?.let { running(it.status, it.admitted) }
                    castsChanged()
                },
                log = ::log,
            )
            casts = cs
            appContext = context
            val s = ReceiverSession(
                server = server,
                events = events,
                gate = gate,
                onChange = { status, admitted ->
                    // Media before the screen hears of the sender, and before its offer (same thread).
                    cs.admittedChanged(admitted)
                    onLinks { hub.admittedChanged(admitted) }
                    running(status, admitted)
                },
                onSessionMessage = cs::onMessage,
                onSessionEnded = { connection ->
                    cs.onSessionEnded(connection)
                    onLinks { hub.endSession(connection) }
                },
                log = ::log,
            ).start()
            session = s
            reachSwitch = ReachReceiver(
                feed = server::feed,
                gateReach = s::setReach,
                casts = { s.admitted.filter { it.viaRelay }.map { it.connection }.toSet() },
                isFull = { s.admitted.size >= gateConfig.maxScreens },
                onView = { refresh() },
                log = ::log,
            )
            reach = reachSwitch
            reachThread = Executors.newSingleThreadExecutor { r -> Thread(r, "openplay-reach").apply { isDaemon = true } }
            refresh = { session?.let { running(it.status, it.admitted) } }
            server.start()
            paired = store
            running(GateStatus.Waiting, emptyList())
            log("receiver listening on port $port")
            val adv = NsdReceiverAdvertiser(context, ::log)
            advertiser = adv
            try {
                adv.register(name, port, ReceiverTxt.properties(name, identity.fingerprint, port, 30).toMap())
            } catch (e: RuntimeException) {
                // Degraded, not fatal: a sender can still add this receiver by address.
                log("mDNS registration failed: ${e.javaClass.simpleName}")
            }
        } catch (e: Exception) {
            log("receiver failed to start: ${e.javaClass.simpleName}")
            publish(State.Failed("The receiver could not start (${e.javaClass.simpleName})."))
        } catch (e: UnsatisfiedLinkError) {
            log("pairing library failed to load: ${e.javaClass.simpleName}")
            publish(State.Failed("The pairing library could not be loaded."))
        }
    }

    /** The links hub, its thread and its files; [refresh] redraws when its view changes. */
    private fun startLinks(context: Context, server: SignalingServer): LinksHub {
        val thread = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "openplay-links").apply { isDaemon = true } }
        val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "openplay-files").apply { isDaemon = true } }
        val files = ReceivedFiles(
            root = context.noBackupFilesDir.toPath().resolve("quick-send"),
            exporter = AndroidLinks.exporter(context),
            worker = worker,
            log = ::log,
        )
        val hub = LinksHub(
            reply = { connection, message -> server.transport.send(connection, message) },
            clock = { android.os.SystemClock.elapsedRealtime() },
            files = files,
            platform = AndroidLinks.platform(context, ::log),
            post = { action -> onLinks(action) },
            onChange = { view ->
                linksView = view
                refresh()
            },
            log = ::log,
        )
        linksThread = thread
        filesWorker = worker
        links = hub
        // Files verified before the app was closed are saved now; say so, not silently.
        files.cleanUp { count, where -> onLinks { hub.notice("$count file(s) received before OpenPlay was closed were saved in $where.") } }
        thread.scheduleWithFixedDelay({ step { hub.tick() } }, TICK_MS, TICK_MS, TimeUnit.MILLISECONDS)
        return hub
    }

    private const val TICK_MS = 200L

    /** Runs [action] on the links thread; an exception is logged by class, never thrown into the thread. */
    private fun onLinks(action: () -> Unit) {
        try {
            linksThread?.execute { step(action) }
        } catch (_: RejectedExecutionException) {
            // Stopped.
        }
    }

    private fun step(action: () -> Unit) {
        try {
            action()
        } catch (e: Exception) {
            log("links step failed: ${e.javaClass.simpleName}")
        }
    }

    private fun openMedia(
        engine: MediaEngine,
        connection: ConnectionId,
        iceServers: List<String>,
        events: CastSessions.MediaEvents,
        server: SignalingServer,
        hub: LinksHub,
    ): CastSessions.CastMedia {
        val media = ReceiverMedia(
            engine = engine,
            signaling = { message -> server.transport.send(connection, message) },
            video = VideoOut,
            listener = object : ReceiverMedia.Listener {
                override fun onConnected() {
                    events.onConnected()
                    // Said in the accept too, but a sender older than that field starts higher.
                    val most = screenOf(appContext ?: return)?.maxKbps() ?: return
                    bitrates[connection] = BitrateController(most)
                    server.transport.send(connection, SignalingMessage.BitrateHint(most, BitrateHintReason.RECOVERY))
                    log("asked for at most $most kbps")
                }

                override fun onFirstFrame(msSinceOffer: Long, width: Int, height: Int) {
                    log("cast first frame ${width}x$height, $msSinceOffer ms after the offer")
                    events.onFirstFrame()
                }

                override fun onFailed(reason: String) = events.onFailed(reason)

                override fun onDisconnected() = events.onDisconnected()

                override fun onSoundTrack() {
                    refresh()
                }

                override fun onDataChannel(channel: WebRtcDataChannel) = onLinks {
                    channel.setOnClosed { step { hub.channelClosed(connection, channel) } }
                    hub.onChannel(connection, channel)
                }
            },
            log = ::log,
            acceptChannel = { label -> hub.accepts(connection, label) },
            channelThread = { r -> onLinks { r.run() } },
            iceServers = iceServers,
        )
        return object : CastSessions.CastMedia {
            override fun onMessage(message: SignalingMessage) = media.onSessionMessage(message)

            override fun close() = media.close()

            override fun toString() = "media"
        }.also { medias[connection] = media }
    }

    private val medias = java.util.concurrent.ConcurrentHashMap<ConnectionId, ReceiverMedia>()

    /** Decides each sender's bitrate from what the network does to its video. Used on that cast's media thread. */
    private val bitrates = java.util.concurrent.ConcurrentHashMap<ConnectionId, BitrateController>()

    /** The whole screen in pixels, bars included, as held sideways: what a cast fills. */
    private fun screenOf(context: Context): Resolution? {
        val display = context.getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY) ?: return null
        val p = android.graphics.Point()
        @Suppress("DEPRECATION")
        display.getRealSize(p)
        val long = maxOf(p.x, p.y).toUInt()
        val short = minOf(p.x, p.y).toUInt()
        // A size the sender would refuse is better not said.
        return if (short in MIN_SCREEN_SIDE..MAX_SCREEN_SIDE && long <= MAX_SCREEN_SIDE) Resolution(long, short) else null
    }

    /** Audio focus and the stats tick follow whether any cast is up. */
    private fun castsChanged() = main.post {
        val live = casts?.casts.orEmpty()
        medias.keys.retainAll(live.map { it.connection }.toSet())
        bitrates.keys.retainAll(medias.keys)
        val audio = appContext?.getSystemService(AudioManager::class.java)
        if (live.isNotEmpty() && focus == null && audio != null) {
            val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                        .build(),
                )
                .build()
            audio.requestAudioFocus(request)
            focus = request
            holdWifi(true)
            main.removeCallbacks(statsTick)
            main.postDelayed(statsTick, STATS_MS)
        } else if (live.isEmpty()) {
            focus?.let { audio?.abandonAudioFocusRequest(it) }
            focus = null
            holdWifi(false)
            main.removeCallbacks(statsTick)
        }
    }

    private var wifi: WifiManager.WifiLock? = null

    /**
     * Main thread. Keeps the Wi-Fi radio awake while a cast is up. Its power saving
     * holds packets back and hands them over in bursts (82 ms on average and up to
     * 718 ms on a Lenovo TB-X304L), which shows as lag and dropped frames.
     */
    private fun holdWifi(on: Boolean) {
        if (!on) {
            wifi?.release()
            wifi = null
            return
        }
        if (wifi != null) return
        @Suppress("DEPRECATION")
        val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) WifiManager.WIFI_MODE_FULL_LOW_LATENCY else WifiManager.WIFI_MODE_FULL_HIGH_PERF
        wifi = appContext?.getSystemService(WifiManager::class.java)?.createWifiLock(mode, "openplay-cast")?.apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private const val STATS_MS = 1000L
    private var ticks = 0L

    /** Media thread. Asks the sender for less when the network loses its video, and for more when it does not. */
    private fun adapt(connection: ConnectionId, s: MediaStats) {
        val hint = bitrates[connection]?.update(
            NetworkSample(s.videoPacketsReceived, s.videoPacketsLost, s.videoJitterMs, s.videoBytes, android.os.SystemClock.elapsedRealtime()),
        ) ?: return
        log("asking for ${hint.kbps} kbps (${hint.reason.wire})")
        transport?.send(connection, SignalingMessage.BitrateHint(hint.kbps, hint.reason))
    }

    /** Numbers only: what A0 and #188 ask to be measured. */
    private val statsTick: Runnable = object : Runnable {
        override fun run() {
            ticks++
            val sample = ticks % (BitrateController.SAMPLE_MS / STATS_MS) == 0L
            for ((connection, media) in medias) {
                media.stats { s ->
                    if (sample) adapt(connection, s)
                    log(
                        "cast stats fps=%.1f decode_ms=%.1f kbps=%.0f frames=%d dropped=%d lost=%d size=%dx%d decoder=%s".format(
                            java.util.Locale.ROOT, s.framesPerSecond, s.decodeMsPerFrame, s.bitrateKbps,
                            s.framesDecoded, s.framesDropped, s.packetsLost, s.width, s.height, s.decoder ?: "-",
                        ),
                    )
                }
            }
            if (medias.isNotEmpty()) main.postDelayed(this, STATS_MS)
        }
    }

    /** Hands [connection]'s decoded sound to [sink] (live captions), or to nobody when `null`. */
    fun setAudioSink(connection: ConnectionId, sink: AudioTrackSink?) {
        medias[connection]?.setAudioSink(sink)
    }

    /** Turns Reach on with what the person typed and agreed to. */
    fun reachOn(settings: ReachSettings) {
        reachNote = null
        onReach { it.turnOn(settings) }
    }

    /** Turns Reach off: its ID stops working and a relayed request on screen is refused. */
    fun reachOff() = onReach {
        // Also called each time the receiving page goes away: say nothing if it was not on.
        if (!it.isOn) return@onReach
        val casting = session?.admitted?.any { sender -> sender.viaRelay } == true
        reachNote = if (casting) ReachWording.OFF_NOTE_CASTING else ReachWording.OFF_NOTE
        it.turnOff()
        refresh()
    }

    private fun onReach(action: (ReachReceiver) -> Unit) {
        val r = reach ?: return
        try {
            reachThread?.execute { step { action(r) } }
        } catch (_: RejectedExecutionException) {
            // Stopped.
        }
    }

    /** The person's answer to the prompt or code on screen. */
    fun decide(connection: ConnectionId, prompt: PromptId, accept: Boolean, remember: Boolean) {
        session?.decide(connection, prompt, accept, remember)
    }

    /** End pressed on a sender's cast: asks the session to end that sender's session. */
    fun endSession(connection: ConnectionId) {
        session?.endSession(connection)
    }

    /** The person answered "<device> wants to …" (an ability). */
    fun decideAbility(connection: ConnectionId, prompt: org.openplay.core.abilities.PromptId, allow: Boolean) =
        onLinks { links?.decideAbility(connection, prompt, allow) }

    /** Accept or Decline on the files offered. */
    fun decideTransfer(connection: ConnectionId, offer: Long, allow: Boolean) =
        onLinks { links?.decideTransfer(connection, offer, allow) }

    /** Cancel on a transfer that is offered or running. */
    fun cancelTransfer(connection: ConnectionId) = onLinks { links?.cancelTransfer(connection) }

    /** The person dismissed a transfer's result. */
    fun dismissTransfer() = onLinks { links?.dismissTransfer() }

    /** "Send clipboard": [clip] was read on the main thread just now, on the press. */
    fun sendClipboard(connection: ConnectionId, clip: AndroidLinks.LocalClip) =
        onLinks { links?.sendClipboard(connection, clip.text, clip.sensitive) }

    /** "Send link" was pressed with [typed] in the box (phone build). */
    fun sendLink(connection: ConnectionId, typed: String) = onLinks { links?.sendLink(connection, typed) }

    /** Open or Dismiss on a link. */
    fun decideLink(id: LinkPromptId, open: Boolean) = onLinks { links?.decideLink(id, open) }

    /** Stop for one ability of one sender. */
    fun stopAbility(connection: ConnectionId, ability: Ability) = onLinks { links?.stopByUser(connection, ability) }

    /** "Forget remembered devices". [done] gets how many are left (0), on the main thread. */
    fun forgetRemembered(done: (Boolean) -> Unit) {
        val store = paired ?: return done(false)
        Thread({
            val ok = try {
                store.forgetAll()
                true
            } catch (e: IOException) {
                log("forget remembered devices failed: ${e.javaClass.simpleName}")
                false
            }
            main.post { done(ok) }
        }, "openplay-forget").start()
    }

    /** How many senders are remembered; call off the main thread. */
    fun rememberedCount(): Int = paired?.count() ?: 0

    /** Stops mDNS and the server; every prompt and code leaves the screen. */
    fun stop() {
        advertiser?.unregister()
        advertiser = null
        // Leaving the receiver turns Reach off: queued on its own thread, as it uses the network.
        val r = reach
        val rt = reachThread
        reach = null
        reachThread = null
        reachNote = null
        r?.let { rt?.execute { step { it.close() } } }
        rt?.shutdown()
        val s = session
        session = null
        paired = null
        started = false
        val c = casts
        casts = null
        val lt = linksThread
        val fw = filesWorker
        // Queued before the thread is forgotten, so every sender's channels close and a
        // transfer in progress is cancelled; onLinks would drop it once linksThread is null.
        links?.let { hub -> lt?.execute { step { hub.endAll() } } }
        linksThread = null
        filesWorker = null
        links = null
        linksView = LinksView()
        refresh = {}
        // Closing the session tells CastSessions every sender ended; closeAll covers what is left.
        if (s != null || c != null) {
            Thread({
                s?.close()
                c?.closeAll()
                // After the media: its channels are freed by then. Pending exports finish first.
                lt?.shutdown()
                fw?.shutdown()
            }, "openplay-stop").start()
        } else {
            lt?.shutdown()
            fw?.shutdown()
        }
        state = State.Starting
    }

    /**
     * The name senders see: the device name the person set, else the model,
     * kept only if it passes the wire's own name check (`checkName`).
     */
    private fun displayName(context: Context): String {
        val candidates = listOfNotNull(
            Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME),
            Build.MODEL,
        )
        for (raw in candidates) {
            val name = raw.trim()
            try {
                checkName("display_name", name)
                return name
            } catch (_: ValidationException) {
            }
        }
        return "OpenPlay"
    }
}
