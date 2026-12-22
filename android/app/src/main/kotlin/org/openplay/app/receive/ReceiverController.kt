package org.openplay.app.receive

import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import org.openplay.core.crypto.JniPairingEngine
import org.openplay.core.crypto.PairedSendersFile
import org.openplay.core.crypto.Pairing
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ReceiverSession
import org.openplay.core.net.ReceiverTxt
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName
import java.io.File
import java.io.IOException
import java.net.BindException
import java.util.concurrent.ArrayBlockingQueue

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
 * No media yet: a sender let in is shown as connected; its SDP and ICE are
 * dropped (#188).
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
        ) : State
    }

    private val main = Handler(Looper.getMainLooper())
    private val listeners = LinkedHashSet<(State) -> Unit>()

    @Volatile
    var state: State = State.Starting
        private set

    private var session: ReceiverSession? = null
    private var advertiser: NsdReceiverAdvertiser? = null
    private var paired: PairedSendersFile? = null
    private var started = false

    private fun log(line: String) = Log.i(TAG, line)

    /** Main thread. Adds [listener] and tells it the current state. */
    fun observe(listener: (State) -> Unit) {
        listeners += listener
        listener(state)
    }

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
            val gate = Gate(
                config = GateConfig(receiverName = name),
                engine = JniPairingEngine(),
                remembered = store,
                fingerprint = identity.fingerprint,
                transport = server.transport,
                onFailure = ReceiverSession.failureLog(::log),
            )
            val port = server.port
            fun running(status: GateStatus, admitted: List<Admitted>) =
                publish(State.Running(name, port, identity.fingerprint, status, admitted))
            val s = ReceiverSession(
                server = server,
                events = events,
                gate = gate,
                onChange = ::running,
                // No media layer yet (#188): SDP, ICE and pings from a sender let in are dropped.
                onSessionMessage = { _, _ -> },
                log = ::log,
            ).start()
            server.start()
            session = s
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

    /** The person's answer to the prompt or code on screen. */
    fun decide(connection: ConnectionId, prompt: PromptId, accept: Boolean, remember: Boolean) {
        session?.decide(connection, prompt, accept, remember)
    }

    fun endSession(connection: ConnectionId) {
        session?.endSession(connection)
    }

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
        val s = session
        session = null
        paired = null
        started = false
        if (s != null) Thread({ s.close() }, "openplay-stop").start()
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
