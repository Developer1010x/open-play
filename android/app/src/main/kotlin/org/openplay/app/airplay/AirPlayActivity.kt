package org.openplay.app.airplay

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.DisplayMetrics
import android.util.Log
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.Button
import android.widget.CheckBox
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.openplay.core.airplay.AirPlayEvent
import org.openplay.core.airplay.AirPlayNative

/**
 * "Receive from Apple devices": the page that runs OpenPlay's Rust AirPlay
 * receiver while it is open. The video is under everything; the waiting text,
 * the Allow prompt and the code are a panel over it; a line of numbers
 * (frames a second, pacing jitter, the hold, late and dropped frames) shows
 * how even the picture is, and a tap on the picture hides or shows it.
 *
 * As the OpenPlay prompt (`ReceiverScreen`): the name is the sender's choice
 * and the prompt says so, "Remember" starts unticked for each prompt, Allow
 * and Deny work only 800 ms after the prompt appears, and nothing here
 * answers for the person.
 */
class AirPlayActivity : Activity(), AirPlayReceiver.Listener, SurfaceHolder.Callback {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var root: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var panel: LinearLayout
    private lateinit var numbers: TextView
    private lateinit var receiver: AirPlayReceiver
    private var decoder: AirPlayDecoder? = null
    private var state: AirPlayReceiver.State = AirPlayReceiver.State.Starting
    private var promptTicket = -1L
    private var promptSince = 0L
    private var remember = false
    private var picture: Pair<Int, Int>? = null
    private var offered = Triple(1280, 720, 30)
    private var note: String? = null

    private val everySecond = object : Runnable {
        override fun run() {
            showNumbers()
            main.postDelayed(this, 1_000)
        }
    }
    private val rearm = Runnable { render() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        video = SurfaceView(this)
        video.holder.addCallback(this)
        root.addView(video, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT, Gravity.CENTER))
        panel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setBackgroundColor(Color.argb(0xe6, 0x12, 0x14, 0x18))
            setPadding(dp(24), dp(24), dp(24), dp(24))
        }
        root.addView(panel, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
        numbers = TextView(this).apply {
            textSize = 12f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.argb(0x99, 0, 0, 0))
            setPadding(dp(8), dp(4), dp(8), dp(4))
            visibility = View.GONE
        }
        root.addView(numbers, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.TOP or Gravity.START))
        root.setOnClickListener {
            if (state is AirPlayReceiver.State.Casting) {
                numbers.visibility = if (numbers.visibility == View.VISIBLE) View.GONE else View.VISIBLE
            }
        }
        root.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> fitPicture() }
        setContentView(root)

        offered = offer()
        receiver = AirPlayReceiver(this, deviceName(), this)
        receiver.start(offered.first, offered.second, offered.third)
    }

    /**
     * The picture to ask the device for: this screen's size, landscape, at
     * most 1920 x 1080, at 60 a second if a hardware decoder here says it can,
     * else 30.
     */
    private fun offer(): Triple<Int, Int, Int> {
        val m = DisplayMetrics()
        @Suppress("DEPRECATION")
        windowManager.defaultDisplay.getRealMetrics(m)
        val long = maxOf(m.widthPixels, m.heightPixels)
        val short = minOf(m.widthPixels, m.heightPixels)
        var w = 1920
        var h = 1080
        if (long < 1920 || short < 1080) {
            w = 1280
            h = 720
        }
        if (!AirPlayDecoder.supports(w, h, 30)) {
            w = 1280
            h = 720
        }
        val fps = if (AirPlayDecoder.supports(w, h, 60)) 60 else 30
        return Triple(w, h, fps)
    }

    override fun onStart() {
        super.onStart()
        main.post(everySecond)
    }

    override fun onStop() {
        main.removeCallbacks(everySecond)
        super.onStop()
    }

    override fun onDestroy() {
        main.removeCallbacks(rearm)
        decoder?.stop()
        decoder = null
        receiver.stop()
        super.onDestroy()
    }

    // ── The receiver ──

    override fun onState(state: AirPlayReceiver.State) {
        this.state = state
        if (state is AirPlayReceiver.State.Waiting && decoder == null && receiver.handle != 0L) {
            decoder = AirPlayDecoder(receiver.handle, offered.first, offered.second, offered.third) { w, h ->
                main.post {
                    picture = w to h
                    fitPicture()
                }
            }.also { d -> video.holder.surface?.takeIf { it.isValid }?.let(d::setSurface) }
        }
        val ticket = when (state) {
            is AirPlayReceiver.State.Asking -> state.ticket
            is AirPlayReceiver.State.ShowingCode -> state.ticket
            else -> -1L
        }
        if (state is AirPlayReceiver.State.Asking && ticket != promptTicket) {
            // Each prompt starts unticked and unarmed.
            remember = false
            promptSince = SystemClock.elapsedRealtime()
        }
        promptTicket = ticket
        render()
    }

    override fun onEvent(event: AirPlayEvent) {
        if (event is AirPlayEvent.Format && event.width > 0 && event.height > 0) {
            picture = event.width to event.height
            fitPicture()
        }
    }

    // ── The surface ──

    override fun surfaceCreated(holder: SurfaceHolder) {
        decoder?.setSurface(holder.surface)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        decoder?.setSurface(null)
    }

    /** The picture as large as fits, at its own shape. */
    private fun fitPicture() {
        val (pw, ph) = picture ?: return
        val rw = root.width
        val rh = root.height
        if (rw == 0 || rh == 0) return
        val scale = minOf(rw.toFloat() / pw, rh.toFloat() / ph)
        val w = (pw * scale).toInt()
        val h = (ph * scale).toInt()
        val lp = video.layoutParams as FrameLayout.LayoutParams
        if (lp.width != w || lp.height != h) {
            lp.width = w
            lp.height = h
            lp.gravity = Gravity.CENTER
            video.layoutParams = lp
        }
    }

    /** The bars go, and their space goes to the picture, while a cast is up. */
    private fun fullScreen(on: Boolean) {
        @Suppress("DEPRECATION")
        root.systemUiVisibility = if (on) {
            View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
        } else {
            View.SYSTEM_UI_FLAG_VISIBLE
        }
    }

    // ── The panel ──

    private fun render() {
        main.removeCallbacks(rearm)
        panel.removeAllViews()
        panel.visibility = View.VISIBLE
        val casting = state is AirPlayReceiver.State.Casting
        // Without a view there is no surface, so the last picture of someone's phone
        // cannot stay on screen after the cast. It comes back, empty, with the code
        // (or with the cast, for a remembered device), before the first frame.
        video.visibility = if (casting || state is AirPlayReceiver.State.ShowingCode) View.VISIBLE else View.GONE
        if (!casting) numbers.visibility = View.GONE
        fullScreen(casting)
        when (val s = state) {
            AirPlayReceiver.State.Starting -> title("Starting…")
            is AirPlayReceiver.State.Failed -> {
                title("Cannot receive from Apple devices")
                text(s.reason)
            }
            is AirPlayReceiver.State.Waiting -> {
                title("Ready for an iPhone, iPad or Mac")
                big(deviceName())
                text("On the Apple device: Control Centre, Screen Mirroring, then this name.")
                text("Both must be on the same Wi-Fi. Port ${s.port}.")
                note?.let { text(it) }
                button("Forget remembered Apple devices", true) {
                    val ok = receiver.forgetRemembered()
                    note = if (ok) "Forgotten. Open this page again and each device needs the code once more." else "Could not forget."
                    render()
                }
                button("Close", true) { finish() }
            }
            is AirPlayReceiver.State.Asking -> {
                val armed = SystemClock.elapsedRealtime() - promptSince >= ARM_AFTER_MS
                title("Allow this device to mirror its screen?")
                if (s.remembered.isNotEmpty()) {
                    big(s.remembered, accent = true)
                    text("A device you remembered, at ${s.peer}. The name was chosen by the device.")
                } else {
                    big("A new device", accent = true)
                    text("At ${s.peer}. After Allow it must type a code shown here. Allow only a device you know.")
                    panel.addView(
                        CheckBox(this).apply {
                            text = "Remember this device (no code next time)"
                            setTextColor(Color.WHITE)
                            isChecked = remember
                            setOnCheckedChangeListener { _, checked -> remember = checked }
                        },
                    )
                }
                val row = LinearLayout(this).apply { gravity = Gravity.CENTER }
                row.addView(makeButton("Allow", armed) { answer(s.ticket, true) })
                row.addView(makeButton("Deny", armed) { answer(s.ticket, false) })
                panel.addView(row)
                if (!armed) main.postDelayed(rearm, ARM_AFTER_MS - (SystemClock.elapsedRealtime() - promptSince) + 20)
            }
            is AirPlayReceiver.State.ShowingCode -> {
                title("Type this code on the Apple device")
                panel.addView(
                    TextView(this).apply {
                        text = s.code.toCharArray().joinToString(" ")
                        textSize = 56f
                        typeface = Typeface.MONOSPACE
                        setTypeface(typeface, Typeface.BOLD)
                        setTextColor(Color.WHITE)
                        gravity = Gravity.CENTER
                        setPadding(0, dp(24), 0, dp(24))
                    },
                )
                text("One try. A wrong code ends this attempt.")
            }
            is AirPlayReceiver.State.Casting -> {
                // The picture has the screen; the numbers line shows on a tap.
                panel.visibility = View.GONE
                Log.i(TAG, "cast on screen")
            }
        }
    }

    private fun answer(ticket: Long, allow: Boolean) {
        // A tap before the buttons were armed, or for a prompt no longer shown, does nothing.
        if (ticket != promptTicket || SystemClock.elapsedRealtime() - promptSince < ARM_AFTER_MS) return
        receiver.decide(ticket, allow, allow && remember)
        remember = false
    }

    private fun showNumbers() {
        val h = receiver.handle
        if (h == 0L || state !is AirPlayReceiver.State.Casting) return
        val s = try {
            AirPlayNative.stats(h)
        } catch (_: RuntimeException) {
            return
        }
        val line = "${s[0]} fps  ${s[1] / 1000} kbit/s  jitter ${s[2] / 1000.0} ms  hold ${s[5] / 1000.0} ms  late ${s[3]}  dropped ${s[4]}  ${decoder?.decoderName.orEmpty()}"
        numbers.text = line
        // The same numbers in the log, for a test record. No content, no names.
        Log.i(TAG, "pacing: $line")
    }

    private fun deviceName(): String {
        val raw = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL ?: ""
        val clean = raw.filter { !it.isISOControl() }.trim().take(40)
        return if (clean.isEmpty()) "OpenPlay" else "$clean (OpenPlay)"
    }

    private fun title(s: String) = panel.addView(label(s, 22f, bold = true))

    private fun big(s: String, accent: Boolean = false) =
        panel.addView(label(s, 26f, bold = true).apply { if (accent) setTextColor(Color.rgb(0x3d, 0x8b, 0xfd)) })

    private fun text(s: String) = panel.addView(label(s, 16f, bold = false))

    private fun label(s: String, size: Float, bold: Boolean) = TextView(this).apply {
        text = s
        textSize = size
        setTextColor(Color.WHITE)
        if (bold) setTypeface(typeface, Typeface.BOLD)
        gravity = Gravity.CENTER
        setPadding(0, dp(6), 0, dp(6))
    }

    private fun button(label: String, enabled: Boolean, onClick: () -> Unit) = panel.addView(makeButton(label, enabled, onClick))

    private fun makeButton(label: String, enabled: Boolean, onClick: () -> Unit) = Button(this).apply {
        text = label
        isEnabled = enabled
        minimumWidth = dp(140)
        minimumHeight = dp(48)
        setOnClickListener { onClick() }
    }

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    companion object {
        private const val TAG = "OpenPlayAirPlay"

        /** As `QuestionSlot.ARM_AFTER_MS`. */
        private const val ARM_AFTER_MS = 800L

        fun open(context: Context) = context.startActivity(Intent(context, AirPlayActivity::class.java))
    }
}
