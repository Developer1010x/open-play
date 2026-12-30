package org.openplay.app.receive.captions

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.speech.SpeechRecognizer
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import org.openplay.app.receive.ReceiverController
import org.openplay.app.ui.Kit
import org.openplay.app.ui.RecentsPicture
import org.openplay.core.captions.CaptionsView
import org.openplay.core.captions.CastCaptions
import org.openplay.core.captions.LiveCaptions
import org.openplay.core.captions.Notice
import org.openplay.core.captions.Phase
import org.openplay.core.captions.SecondTick
import org.openplay.core.captions.SpeechBackend
import org.openplay.core.captions.captionsUnavailable
import org.webrtc.AudioTrackSink

/**
 * The captions switch and band of the cast page (#194). The rules are
 * core-captions' [CastCaptions]; this draws them and joins them to the cast's
 * sound and to Android's recogniser. Main thread only.
 *
 * The words are drawn as plain text in views that are never saved, offered to
 * content capture or given an id.
 */
class CaptionsControls(
    private val activity: Activity,
    kit: Kit,
    private val recents: RecentsPicture,
    private val onNotice: () -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())

    /** The switch, for the cast's top bar. */
    val button = kit.button(LABEL_OFF) { switch.toggle(unavailable()) }

    /** Why the switch is greyed out, or why captions went off; under the top bar's row. */
    val reason = TextView(activity).apply {
        setTextColor(Color.WHITE)
        textSize = 14f
        setPadding(dp(12), dp(4), dp(12), 0)
        visibility = View.GONE
    }

    private val header = TextView(activity).apply {
        setTextColor(Color.rgb(117, 240, 232))
        textSize = 14f
        gravity = Gravity.CENTER
    }

    private val words = TextView(activity).apply {
        setTextColor(Color.WHITE)
        textSize = 22f
        gravity = Gravity.CENTER
        maxLines = 2
        isSaveEnabled = false
    }

    /** Over the picture while captions are not off, whether or not the bars show. */
    val band = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(Color.argb(0xE6, 0, 0, 0))
        setPadding(dp(16), dp(6), dp(16), dp(10))
        addView(header)
        addView(words)
        visibility = View.GONE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
        }
    }

    private var cast: Long? = null
    private var noticed: Notice? = null
    private var hasSound = false
    private val tick = SecondTick(
        post = { r, delay -> main.postDelayed(r, delay) },
        cancel = main::removeCallbacks,
        action = { switch.tick(microphoneAllowed()) },
    )

    private val switch: CastCaptions = CastCaptions(
        audio = { connection, to -> ReceiverController.setAudioSink(connection, to?.let(::sink)) },
        backend = ::backend,
        changed = ::draw,
    )

    /**
     * The cast whose picture is shown (`null` while none is) and whether it has
     * sound. Captions pause while hidden; another cast starts with them off.
     */
    fun follow(shown: Long?, sound: Boolean) {
        cast = shown
        hasSound = sound
        switch.follow(shown, ::unavailable)
        draw(switch.view)
    }

    /** The screen is left: captions off. */
    fun leave() {
        cast = null
        switch.leave()
        draw(switch.view)
    }

    private fun unavailable(): Notice? = captionsUnavailable(
        Build.VERSION.SDK_INT,
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            runCatching { SpeechRecognizer.isOnDeviceRecognitionAvailable(activity) }.getOrDefault(false),
        hasSound,
        microphoneAllowed(),
    )

    private fun microphoneAllowed() =
        activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** [captionsUnavailable] refuses anything older than 33 before [SpeechBackend.start] could be called. */
    private fun backend(): SpeechBackend =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            AndroidSpeechBackend(activity.applicationContext)
        } else {
            object : SpeechBackend {
                override fun start(captions: LiveCaptions) = captions.onRecognizerGone(problem = true, why = Notice.NEEDS_NEWER_ANDROID)

                override fun stop() {}
            }
        }

    /** On libwebrtc's audio thread. An exception out of it would abort the app, so none leaves. */
    private fun sink(to: LiveCaptions) = AudioTrackSink { data, bitsPerSample, sampleRate, channels, frames, _ ->
        try {
            to.onAudio(data, bitsPerSample, sampleRate, channels, frames)
        } catch (_: Throwable) {
            // This piece of sound is not captioned; the speaker still plays it.
        }
    }

    private fun draw(view: CaptionsView) {
        val on = view.phase != Phase.OFF
        val why = if (on || cast == null) null else unavailable()
        button.text = if (on) LABEL_ON else LABEL_OFF
        button.isEnabled = on || why == null
        // The system's picture of the app for the recents list is stored by it and
        // would hold the words. Left off for this activity once captions were on:
        // the picture is taken while leaving, about when they are turned off.
        if (on) recents.hold(RecentsPicture.Reason.CAPTIONS, true)
        val said = why ?: view.notice
        val appeared = view.notice != null && view.notice != noticed
        noticed = view.notice
        reason.text = said?.text ?: ""
        reason.visibility = if (said != null) View.VISIBLE else View.GONE
        band.visibility = if (on) View.VISIBLE else View.GONE
        header.text = view.header ?: ""
        words.text = view.lines.joinToString("\n")
        words.visibility = if (view.lines.isEmpty()) View.GONE else View.VISIBLE
        tick.keep(on)
        if (appeared) onNotice()
    }

    private fun dp(v: Int) = (v * activity.resources.displayMetrics.density).toInt()

    private companion object {
        const val LABEL_OFF = "Turn captions on"
        const val LABEL_ON = "Turn captions off"
    }
}
