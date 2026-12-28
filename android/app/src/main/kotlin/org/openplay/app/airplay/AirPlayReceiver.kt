package org.openplay.app.airplay

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.openplay.BuildConfig
import org.openplay.core.airplay.AirPlayEvent
import org.openplay.core.airplay.AirPlayNative
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.PosixFilePermissions

/**
 * OpenPlay's Rust AirPlay receiver in the app: an iPhone, iPad or Mac mirrors
 * to this device. Off until the person opens the page ([AirPlayActivity]) and
 * stopped when they leave it.
 *
 * The gate is the Rust crate's (`openplay_airplay_rx::gate`): every cast asks
 * Allow first; a new device then types the 4-digit code shown here, one guess;
 * a second device is refused while one is on the prompt, the code or the
 * screen. This class only shows what Rust reports and passes the person's
 * answer back. It answers nothing by itself and has no timer that accepts.
 *
 * Stored app-private (mode 0600, never backed up): the receiver's identity
 * (`airplay-identity.key`) and, only for devices the person ticked "Remember",
 * their public keys and names (`airplay-remembered.txt`). A remembered device
 * skips the code, never Allow.
 */
class AirPlayReceiver(context: Context, private val name: String, private val listener: Listener) {
    /** Who is told what the receiver is doing; the page implements it. */
    interface Listener {
        /** Main thread. */
        fun onState(state: State)

        /** Main thread. The device reports a picture of this size. */
        fun onEvent(event: AirPlayEvent)
    }

    /** What the page shows: starting, failed, waiting for a device, the Allow prompt, the code, or a cast. */
    sealed interface State {
        data object Starting : State

        data class Failed(val reason: String) : State

        data class Waiting(val port: Int) : State

        data class Asking(val ticket: Long, val peer: String, val remembered: String) : State

        data class ShowingCode(val ticket: Long, val code: String) : State

        data class Casting(val name: String) : State
    }

    private val app = context.applicationContext
    private val main = Handler(Looper.getMainLooper())
    private val dir = File(app.filesDir, "openplay")
    private val identityFile = File(dir, "airplay-identity.key")
    private val rememberedFile = File(dir, "airplay-remembered.txt")
    private var multicast: WifiManager.MulticastLock? = null

    @Volatile
    var handle = 0L
        private set

    @Volatile
    private var running = false
    private var port = 0

    /** Main thread only: whether the person ticked "Remember" on the prompt of this cast. */
    private var rememberThisCast = false
    private var state: State = State.Starting

    private fun publish(next: State) {
        state = next
        listener.onState(next)
    }

    /** Main thread. [width] x [height] at [fps] is the picture offered to the device. */
    fun start(width: Int, height: Int, fps: Int) {
        publish(State.Starting)
        Thread({
            try {
                val library = File(app.applicationInfo.nativeLibraryDir, AirPlayNative.LIBRARY)
                if (!library.isFile) {
                    main.post { publish(State.Failed("This build has no AirPlay library. Build it with scripts/android-jni-build.")) }
                    return@Thread
                }
                AirPlayNative.load(library)
                dir.mkdirs()
                val secret = if (identityFile.isFile) identityFile.readBytes().takeIf { it.size == 32 } else null
                val remembered = if (rememberedFile.isFile) rememberedFile.readBytes() else ByteArray(0)
                // mdns-sd (in Rust) needs multicast packets, which Android's Wi-Fi drops without this lock.
                multicast = app.getSystemService(WifiManager::class.java)?.createMulticastLock("openplay-airplay")?.apply {
                    setReferenceCounted(false)
                    acquire()
                }
                val h = AirPlayNative.start(
                    name.toByteArray(Charsets.UTF_8), AirPlayNative.DEFAULT_PORT, secret ?: ByteArray(0), remembered,
                    width, height, fps, MAX_HOLD_MS, BuildConfig.DEBUG,
                )
                if (secret == null) writePrivate(identityFile, AirPlayNative.identitySecret(h))
                port = AirPlayNative.port(h)
                handle = h
                running = true
                Log.i(TAG, "AirPlay receiver listening on port $port, offering ${width}x$height at $fps")
                main.post { publish(State.Waiting(port)) }
                events(h)
            } catch (e: Exception) {
                Log.e(TAG, "AirPlay receiver failed to start: ${e.javaClass.simpleName}")
                main.post { publish(State.Failed("The AirPlay receiver could not start (${e.javaClass.simpleName}).")) }
            } catch (e: UnsatisfiedLinkError) {
                main.post { publish(State.Failed("The AirPlay library could not be loaded.")) }
            }
        }, "openplay-airplay-events").start()
    }

    private fun events(h: Long) {
        while (running) {
            val line = try {
                AirPlayNative.nextEvent(h, 500)
            } catch (_: RuntimeException) {
                return // stopped
            }
            if (line.isEmpty()) continue
            val event = AirPlayEvent.parse(String(line, Charsets.UTF_8)) ?: continue
            if (event is AirPlayEvent.Trace) {
                Log.i(TAG, "trace: ${event.line}")
                continue
            }
            main.post { if (running) apply(event) }
        }
    }

    /** Main thread. */
    private fun apply(event: AirPlayEvent) {
        when (event) {
            is AirPlayEvent.Ask -> {
                Log.i(TAG, "prompt ${event.ticket} up")
                rememberThisCast = false
                publish(State.Asking(event.ticket, event.peer, event.remembered))
            }
            is AirPlayEvent.Code -> {
                Log.i(TAG, "code for ${event.ticket} on screen")
                publish(State.ShowingCode(event.ticket, event.code))
            }
            is AirPlayEvent.Clear -> {
                Log.i(TAG, "prompt or code ${event.ticket} taken down")
                val s = state
                // Only the prompt or code of this ticket comes down.
                if ((s is State.Asking && s.ticket == event.ticket) || (s is State.ShowingCode && s.ticket == event.ticket)) {
                    publish(State.Waiting(port))
                }
            }
            is AirPlayEvent.Remember -> if (rememberThisCast) store(event)
            is AirPlayEvent.CastStarted -> publish(State.Casting(event.name))
            AirPlayEvent.CastEnded -> {
                rememberThisCast = false
                publish(State.Waiting(port))
            }
            else -> {}
        }
        listener.onEvent(event)
    }

    /** Main thread. The person's answer to the prompt of [ticket]. */
    fun decide(ticket: Long, allow: Boolean, remember: Boolean) {
        val h = handle
        if (h == 0L) return
        rememberThisCast = allow && remember
        val taken = try {
            AirPlayNative.decide(h, ticket, allow)
        } catch (_: RuntimeException) {
            false
        }
        if (!allow || !taken) {
            val s = state
            if (s is State.Asking && s.ticket == ticket) publish(State.Waiting(port))
        }
    }

    private fun store(event: AirPlayEvent.Remember) {
        Thread({
            try {
                val old = if (rememberedFile.isFile) rememberedFile.readText(Charsets.UTF_8) else ""
                val kept = old.lines().filter { it.isNotEmpty() && !it.startsWith(event.keyHex + "\t") }
                val text = (kept + "${event.keyHex}\t${event.name}").joinToString("\n", postfix = "\n")
                writePrivate(rememberedFile, text.toByteArray(Charsets.UTF_8))
            } catch (e: IOException) {
                Log.w(TAG, "could not store the remembered device: ${e.javaClass.simpleName}")
            }
        }, "openplay-airplay-store").start()
    }

    /** How many Apple devices are remembered; any thread. */
    fun rememberedCount(): Int = try {
        if (rememberedFile.isFile) rememberedFile.readLines().count { it.isNotEmpty() } else 0
    } catch (_: IOException) {
        0
    }

    /** Forget every remembered Apple device. The running receiver must be restarted to drop them too. */
    fun forgetRemembered(): Boolean = !rememberedFile.exists() || rememberedFile.delete()

    /** Main thread. Every connection closes and every prompt is Deny. */
    fun stop() {
        running = false
        val h = handle
        handle = 0
        if (h != 0L) {
            try {
                AirPlayNative.stop(h)
            } catch (_: RuntimeException) {
            }
        }
        multicast?.let { if (it.isHeld) it.release() }
        multicast = null
    }

    private fun writePrivate(file: File, bytes: ByteArray) {
        val tmp = File(file.parentFile, file.name + ".tmp")
        Files.deleteIfExists(tmp.toPath())
        Files.createFile(tmp.toPath(), PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")))
        tmp.writeBytes(bytes)
        Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
    }

    companion object {
        private const val TAG = "OpenPlayAirPlay"

        /**
         * The most delay added for even motion. Only as much as the link needs is
         * used (`playout::ReleaseClock`). 40 was too little for a real iPhone on
         * home Wi-Fi: the hold sat at the limit and one frame in six was late.
         */
        const val MAX_HOLD_MS = 150
    }
}
