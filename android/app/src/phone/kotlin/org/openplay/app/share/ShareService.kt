package org.openplay.app.share

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import android.provider.Settings
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import java.io.File
import java.io.IOException
import org.openplay.core.crypto.Pairing
import org.openplay.core.protocol.Resolution
import org.openplay.core.protocol.SessionEndReason
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.reach.ReachWording
import org.openplay.core.sender.HostPort
import org.openplay.core.sender.InstallId
import org.openplay.core.sender.JniSenderPairing
import org.openplay.core.sender.OpenResult
import org.openplay.core.sender.ReceiverTarget
import org.openplay.core.sender.ShareOffer
import org.openplay.core.sender.ShareRefused
import org.openplay.core.sender.ShareSender
import org.openplay.core.sender.SignalingConnection

/**
 * The share while it runs: a foreground service of type `mediaProjection`, with
 * a notification that names the receiver and has Stop (design note, 9a). Phone
 * build only; the board's manifest and dex are checked to have none of it.
 *
 * One share is: the consent the user just gave (used once, never stored), then
 * [ShareSender.open] (Allow, then the code, the receiver's proof), then capture
 * and the offer. Stop (here, in the notification or on the screen), the
 * projection ending (the user revoked it from the system, or the system ended
 * it), "Stop after" and a refusal each end it. A lost session is reconnected
 * only by asking Allow again, a few times, on the same capture.
 *
 * A share through a relay ([ReceiverTarget.Reach], EXPERIMENTAL) is one cast:
 * no reconnect, since its ID is used up, and no more than
 * [ReachWording.SENDER_DIRECT_LIMIT_MS] to find a direct way for the video.
 */
class ShareService : Service() {
    @Volatile
    private var worker: Thread? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                ShareState.requestStop()
                if (worker == null) stopSelf()
            }
            ACTION_START -> start(intent)
            else -> stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun start(intent: Intent) {
        val target = targetFrom(intent)
        @Suppress("DEPRECATION")
        val data: Intent? = intent.getParcelableExtra(EXTRA_PROJECTION)
        if (worker != null || target == null || data == null) {
            log("share refused: ${if (worker != null) "one is running" else "bad request"}")
            if (worker == null) stopSelf()
            return
        }
        val sound = intent.getBooleanExtra(EXTRA_SOUND, false) && PlaybackAudio.supported
        val stopAfterMin = intent.getIntExtra(EXTRA_STOP_AFTER_MIN, 0)
        projectionGone = false
        ShareState.begin(target.name, sound)
        // Before the projection is used: Android 14 requires a running
        // mediaProjection foreground service for getMediaProjection.
        val notification = notification(target.name)
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        worker = Thread({
            val end = try {
                run(target, data, sound, stopAfterMin)
            } catch (e: Exception) {
                // Through a relay only the kind: nothing typed may reach a log.
                if (target is ReceiverTarget.Reach) log("share failed: ${e.javaClass.simpleName}") else Log.e("OpenPlayShare", "share failed", e)
                "Sharing failed (${e.javaClass.simpleName})"
            }
            log("share over: $end")
            ShareState.finish(end)
            worker = null
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }, "openplay-share").apply { start() }
    }

    /** Returns the line to show once the share is over. */
    private fun run(target: ReceiverTarget, projection: Intent, sound: Boolean, stopAfterMin: Int): String {
        val library = File(applicationInfo.nativeLibraryDir, LIBRARY)
        if (!library.isFile) return "This build has no pairing library ($LIBRARY). Build it with scripts/android-jni-build."
        Pairing.load(library)
        val pairing = JniSenderPairing()
        val installId = InstallId.loadOrCreate(filesDir.toPath().resolve("openplay/sender-id"), pairing)
        // Remembering receivers waits for the Android Keystore store (design note,
        // decision 7): every share asks for the code.
        val sender = ShareSender(pairing, installId, remembered = null, log = ::log)
        val (sw, sh) = screenSize()
        val (cw, ch) = ShareMedia.captureSize(sw, sh)
        val offer = ShareOffer(displayName(), withSound = sound, size = Resolution(cw.toUInt(), ch.toUInt()), framerate = ShareMedia.FPS.toUInt())
        val deadline = if (stopAfterMin > 0) SystemClock.elapsedRealtime() + stopAfterMin * 60_000L else Long.MAX_VALUE

        var media: ShareMedia? = null
        var everShared = false
        var attempts = 0
        // Through a relay, each way out but Stop, the time set and the receiver's End says
        // that the ID is used up.
        val relayed = target is ReceiverTarget.Reach
        fun last(reason: String) = if (relayed) ReachWording.lastWord(reason) else reason
        try {
            while (true) {
                if (ShareState.isStopRequested) return "Sharing stopped"
                val opened = try {
                    sender.open(target, offer, ShareState.control)
                } catch (e: ShareRefused) {
                    val why = e.message ?: "Sharing stopped"
                    return if (ShareState.isStopRequested) why else last(why)
                } catch (e: IOException) {
                    // A relay's failures carry fixed texts for the user (ReachException).
                    OpenResult.NotNow(e.message?.takeIf { relayed } ?: "Could not reach ${target.name}")
                }
                val open = when (opened) {
                    is OpenResult.NotNow -> {
                        // Retried only after a share that was running was lost; each
                        // retry is a new Allow.
                        if (relayed || !everShared || ++attempts > MAX_RECONNECTS) return last(opened.reason)
                        ShareState.update { it.copy(phase = ShareState.Phase.RECONNECTING, status = "Connection lost — reconnecting...") }
                        SystemClock.sleep(RECONNECT_DELAY_MS)
                        continue
                    }
                    is OpenResult.Open -> opened
                }
                attempts = 0
                // Capture starts only now, after the receiver has accepted (as the
                // Linux sender builds its pipeline only after acceptance).
                val m = media ?: ShareMedia(this, projection, sound, sw, sh, ::projectionEnded, ::log).also { media = it }
                when (val outcome = stream(open, m, target, deadline)) {
                    Outcome.LOST -> {
                        if (relayed) return last("The connection to ${target.name} was lost")
                        everShared = true
                        if (++attempts > MAX_RECONNECTS) return "The connection to ${target.name} was lost"
                        ShareState.update { it.copy(phase = ShareState.Phase.RECONNECTING, status = "Connection lost — reconnecting...") }
                        SystemClock.sleep(RECONNECT_DELAY_MS)
                    }
                    Outcome.NO_DIRECT, Outcome.MEDIA_FAILED -> return last(outcome.text)
                    else -> return outcome.text
                }
            }
        } finally {
            media?.close()
        }
    }

    private enum class Outcome(val text: String) {
        STOPPED("Sharing stopped"),
        TIME_UP("Sharing stopped: the time set in \"Stop after\" is up"),
        RECEIVER_ENDED("The receiver ended the share"),
        PROJECTION_ENDED("Sharing stopped: screen capture was ended"),
        MEDIA_FAILED("Sharing failed: the video connection could not be made"),
        NO_DIRECT(ReachWording.SENDER_NO_DIRECT),
        LOST(""),
    }

    @Volatile
    private var projectionGone = false

    private fun projectionEnded() {
        projectionGone = true
    }

    /** Pumps signaling between the receiver and the peer till the share ends. */
    private fun stream(open: OpenResult.Open, media: ShareMedia, target: ReceiverTarget, deadline: Long): Outcome {
        val connection = open.connection
        val name = target.name
        val relayed = target is ReceiverTarget.Reach
        val connected = java.util.concurrent.atomic.AtomicBoolean(false)
        val noWay = java.util.concurrent.atomic.AtomicBoolean(false)
        val directBy = SystemClock.elapsedRealtime() + ReachWording.SENDER_DIRECT_LIMIT_MS
        val mediaFailed = java.util.concurrent.atomic.AtomicBoolean(false)
        val peer = media.newPeer(
            signaling = { connection.send(it) },
            listener = object : SenderPeer.Listener {
                override fun onConnected() {
                    connected.set(true)
                    ShareState.update {
                        it.copy(phase = ShareState.Phase.SHARING, status = "Sharing to $name", wantsCode = false)
                    }
                }

                override fun onFailed(reason: String) {
                    // As `no_way_found`: a VPN does not mend a broken encoder.
                    if (relayed && reason == "connection failed") noWay.set(true)
                    mediaFailed.set(true)
                }
            },
            maxBitrateKbps = open.accepted.negotiated.maxBitrateKbps,
            dataChannels = open.accepted.dataChannels,
            iceServers = target.iceServers,
        )
        // Touch control, Camera Link and Notice Sync ride on this session: asked
        // for after SessionAccept, each channel opened only after its grant.
        val abilities = ShareAbilities(this, open.accepted.dataChannels, { connection.send(it) }, peer, ::log, relayed)
        ShareAbilities.current = abilities
        ShareState.update { it.copy(phase = ShareState.Phase.SHARING, status = "Starting the video to $name...", wantsCode = false) }
        try {
            while (true) {
                when {
                    ShareState.isStopRequested -> return end(connection, Outcome.STOPPED)
                    projectionGone -> return end(connection, Outcome.PROJECTION_ENDED)
                    SystemClock.elapsedRealtime() >= deadline -> return end(connection, Outcome.TIME_UP)
                    noWay.get() || (relayed && !connected.get() && SystemClock.elapsedRealtime() >= directBy) -> {
                        connection.send(SignalingMessage.SessionEnd(SessionEndReason.ERROR))
                        connection.close()
                        return Outcome.NO_DIRECT
                    }
                    mediaFailed.get() -> {
                        connection.send(SignalingMessage.SessionEnd(SessionEndReason.ERROR))
                        connection.close()
                        return if (relayed) Outcome.MEDIA_FAILED else Outcome.LOST
                    }
                }
                when (val next = connection.poll(200)) {
                    null -> {}
                    SignalingConnection.Incoming.Closed -> return Outcome.LOST
                    is SignalingConnection.Incoming.Message -> when (val m = next.message) {
                        is SignalingMessage.SessionEnd -> {
                            connection.close()
                            return if (m.reason == SessionEndReason.NETWORK_LOST) Outcome.LOST else Outcome.RECEIVER_ENDED
                        }
                        is SignalingMessage.Ping -> connection.send(SignalingMessage.Pong(m.timestampMs, System.currentTimeMillis().toULong()))
                        is SignalingMessage.Ability -> abilities.onSignaling(m.ability)
                        else -> peer.onSignaling(m)
                    }
                }
            }
        } finally {
            // The abilities' channels close before the peer they ride on.
            ShareAbilities.current = null
            abilities.end()
            peer.close()
        }
    }

    private fun end(connection: SignalingConnection, outcome: Outcome): Outcome {
        connection.send(SignalingMessage.SessionEnd(SessionEndReason.USER_STOPPED))
        connection.close()
        return outcome
    }

    private fun notification(receiver: String): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Screen sharing", NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(
            this, 1, Intent(this, ShareService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        val open = PendingIntent.getActivity(
            this, 2, Intent(this, ShareActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_menu_upload)
            .setContentTitle("Sharing your screen")
            .setContentText("To $receiver")
            .setOngoing(true)
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()
    }

    @Suppress("DEPRECATION")
    private fun screenSize(): Pair<Int, Int> {
        val display = getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
        val metrics = DisplayMetrics().also { display.getRealMetrics(it) }
        return metrics.widthPixels to metrics.heightPixels
    }

    private fun displayName(): String =
        Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() } ?: Build.MODEL

    override fun onDestroy() {
        ShareState.requestStop()
        super.onDestroy()
    }

    companion object {
        const val ACTION_START = "org.openplay.share.START"
        const val ACTION_STOP = "org.openplay.share.STOP"
        const val EXTRA_PROJECTION = "projection"
        const val EXTRA_SOUND = "sound"
        const val EXTRA_STOP_AFTER_MIN = "stop_after_min"
        private const val EXTRA_KIND = "kind"
        private const val EXTRA_NAME = "name"
        private const val EXTRA_HOSTS = "hosts"
        private const val EXTRA_PORT = "port"
        private const val EXTRA_FP = "fp"
        private const val CHANNEL = "share"
        private const val NOTIFICATION_ID = 7290
        private const val LIBRARY = "libopenplay_crypto_jni.so"
        const val MAX_RECONNECTS = 3
        private const val RECONNECT_DELAY_MS = 2_000L

        fun log(line: String) {
            Log.i("OpenPlayShare", line)
        }

        /** The target as extras. A [ReceiverTarget.Discovered] is rebuilt through its checks, never trusted as given. */
        fun putTarget(intent: Intent, target: ReceiverTarget): Intent = when (target) {
            is ReceiverTarget.Reach -> intent.putExtra(EXTRA_KIND, "reach").also { ShareState.handOver(target) }
            is ReceiverTarget.Discovered -> intent.putExtra(EXTRA_KIND, "discovered")
                .putExtra(EXTRA_NAME, target.name)
                .putStringArrayListExtra(EXTRA_HOSTS, ArrayList(target.addresses.map { it.host }))
                .putExtra(EXTRA_PORT, target.addresses.first().port)
                .putExtra(EXTRA_FP, target.fingerprint)
            is ReceiverTarget.Manual -> intent.putExtra(EXTRA_KIND, "manual")
                .putStringArrayListExtra(EXTRA_HOSTS, arrayListOf(target.address.host))
                .putExtra(EXTRA_PORT, target.address.port)
        }

        private fun targetFrom(intent: Intent): ReceiverTarget? {
            if (intent.getStringExtra(EXTRA_KIND) == "reach") return ShareState.takeReach()
            val hosts = intent.getStringArrayListExtra(EXTRA_HOSTS) ?: return null
            val port = intent.getIntExtra(EXTRA_PORT, 0)
            return when (intent.getStringExtra(EXTRA_KIND)) {
                "discovered" -> ReceiverTarget.Discovered.fromAdvert(
                    intent.getStringExtra(EXTRA_NAME).orEmpty(), intent.getStringExtra(EXTRA_NAME), intent.getStringExtra(EXTRA_FP), hosts, port,
                )
                "manual" -> hosts.singleOrNull()?.takeIf { port in 1..65535 }?.let { ReceiverTarget.Manual(HostPort(it, port)) }
                else -> null
            }
        }

        fun stop(context: Context) {
            ShareState.requestStop()
            context.startService(Intent(context, ShareService::class.java).setAction(ACTION_STOP))
        }
    }
}
