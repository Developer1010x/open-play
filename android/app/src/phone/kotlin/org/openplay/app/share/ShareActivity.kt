package org.openplay.app.share

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import org.openplay.BuildConfig
import org.openplay.core.sender.ReceiverTarget

/**
 * "Share screen" (#190, #192), phone build only: pick a receiver found on the
 * network, or type an address (then the code is the only check, and the page
 * says so); "Share phone sound" (off by default, Android 10+), "Stop after";
 * then Android's own screen-capture dialog, every time (no stored token). While
 * the receiver shows a code, a field takes it; Stop ends the share.
 */
class ShareActivity : Activity() {
    private lateinit var status: TextView
    private lateinit var receivers: LinearLayout
    private lateinit var address: EditText
    private lateinit var sound: Switch
    private lateinit var stopAfter: EditText
    private lateinit var codeRow: LinearLayout
    private lateinit var code: EditText
    private lateinit var stop: Button
    private lateinit var choose: LinearLayout
    private lateinit var extras: LinearLayout
    private lateinit var abilityStatus: TextView
    private lateinit var notices: Switch
    private var showingNotices = false
    private lateinit var browser: NsdBrowser
    private var pending: ReceiverTarget? = null
    private var tone: TestTone? = null

    private val listener: (ShareState.View) -> Unit = ::show
    private val abilities: (AbilitiesState.View) -> Unit = ::showAbilities

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle("Share screen")
        val pad = (16 * resources.displayMetrics.density).toInt()
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }
        status = TextView(this).apply { textSize = 18f }
        column.addView(status)

        codeRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        code = EditText(this).apply {
            hint = "6-digit code"
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
            imeOptions = EditorInfo.IME_ACTION_DONE
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            setOnEditorActionListener { _, _, _ ->
                sendCode()
                true
            }
        }
        codeRow.addView(code)
        codeRow.addView(Button(this).apply {
            text = "Send code"
            setOnClickListener { sendCode() }
        })
        column.addView(codeRow)
        stop = Button(this).apply {
            text = "Stop sharing"
            setOnClickListener { ShareService.stop(this@ShareActivity) }
        }
        column.addView(stop)

        // While sharing: the phone abilities, each asked of the computer only
        // when the person chooses it (#199, #191, #198).
        extras = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        extras.addView(Button(this).apply {
            text = "Control the computer"
            setOnClickListener { startActivity(Intent(this@ShareActivity, ControlActivity::class.java)) }
        })
        extras.addView(Button(this).apply {
            text = "Use as webcam"
            setOnClickListener { startActivity(Intent(this@ShareActivity, org.openplay.app.webcam.WebcamActivity::class.java)) }
        })
        notices = Switch(this).apply {
            text = "Send notifications to the computer"
            isChecked = false
            setOnCheckedChangeListener { _, on ->
                if (showingNotices) return@setOnCheckedChangeListener
                val a = ShareAbilities.current
                if (on) a?.askNotices() else a?.stopNotices()
            }
        }
        extras.addView(notices)
        extras.addView(TextView(this).apply {
            text = "Only apps you chose in Notice Sync are sent (none at first), and only while this switch is on. " +
                "Private notifications go as their short public version; secret ones never."
        })
        abilityStatus = TextView(this)
        extras.addView(abilityStatus)
        column.addView(extras)

        choose = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        choose.addView(TextView(this).apply {
            text = "Receivers on this network"
            setPadding(0, pad, 0, 0)
        })
        receivers = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        choose.addView(receivers)
        choose.addView(TextView(this).apply {
            text = "Or type its address. A receiver added by address is not checked by its certificate: the code shown on it is the check."
            setPadding(0, pad, 0, 0)
        })
        address = EditText(this).apply {
            hint = "Address, for example 192.168.1.20"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            if (BuildConfig.DEBUG) intent.getStringExtra(EXTRA_ADDRESS)?.let { setText(it) }
        }
        choose.addView(address)
        choose.addView(Button(this).apply {
            text = "Share to this address"
            setOnClickListener {
                val target = ReceiverTarget.Manual.parse(address.text.toString())
                if (target == null) status.text = "That is not an address" else share(target)
            }
        })
        sound = Switch(this).apply {
            text = "Share phone sound"
            isChecked = false
            isEnabled = PlaybackAudio.supported
            if (BuildConfig.DEBUG && intent.getBooleanExtra(EXTRA_SOUND, false) && PlaybackAudio.supported) isChecked = true
        }
        choose.addView(sound)
        choose.addView(TextView(this).apply {
            text = if (PlaybackAudio.supported) {
                "Only what apps play, never the microphone. Apps that do not allow capture, and calls, stay silent."
            } else {
                "Sharing sound needs Android 10 or later."
            }
        })
        stopAfter = EditText(this).apply {
            hint = "Stop after (minutes, empty for no limit)"
            inputType = InputType.TYPE_CLASS_NUMBER
        }
        choose.addView(stopAfter)
        column.addView(choose)

        setContentView(ScrollView(this).apply {
            fitsSystemWindows = true
            addView(column)
        })
        browser = NsdBrowser(this, ::showReceivers)
        if (BuildConfig.DEBUG) TestTone.fromIntent(intent)?.let { tone = it.also(TestTone::start) }
    }

    override fun onStart() {
        super.onStart()
        ShareState.observe(listener)
        AbilitiesState.observe(abilities)
        browser.start()
    }

    override fun onStop() {
        browser.stop()
        ShareState.unobserve(listener)
        AbilitiesState.unobserve(abilities)
        super.onStop()
    }

    override fun onDestroy() {
        tone?.stop()
        super.onDestroy()
    }

    private fun sendCode() {
        ShareState.submitCode(code.text.toString())
        code.text.clear()
        getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(code.windowToken, 0)
    }

    private fun show(view: ShareState.View) {
        status.text = view.status.ifEmpty { "Choose where to share this phone's screen." }
        codeRow.visibility = if (view.wantsCode) View.VISIBLE else View.GONE
        stop.visibility = if (view.live) View.VISIBLE else View.GONE
        choose.visibility = if (view.live) View.GONE else View.VISIBLE
        extras.visibility = if (view.phase == ShareState.Phase.SHARING) View.VISIBLE else View.GONE
    }

    private fun showAbilities(v: AbilitiesState.View) {
        showingNotices = true
        notices.isEnabled = v.available
        notices.isChecked = v.notices != AbilitiesState.Phase.OFF
        showingNotices = false
        abilityStatus.text = listOfNotNull(
            v.noticesText.takeIf { it.isNotEmpty() },
            "Notification access is off in Android's settings, so nothing can be read."
                .takeIf { v.notices == AbilitiesState.Phase.ON && !org.openplay.app.notices.Notices.hasAccess(this) },
        ).joinToString("\n")
    }

    private fun showReceivers(list: List<ReceiverTarget.Discovered>) {
        receivers.removeAllViews()
        if (list.isEmpty()) receivers.addView(TextView(this).apply { text = "None found yet." })
        for (target in list) {
            receivers.addView(Button(this).apply {
                text = target.name
                setOnClickListener { share(target) }
            })
        }
    }

    private fun share(target: ReceiverTarget) {
        if (ShareState.view.live) return
        pending = target
        val wanted = mutableListOf<String>()
        if (sound.isChecked && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            wanted += Manifest.permission.RECORD_AUDIO
        }
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            wanted += Manifest.permission.POST_NOTIFICATIONS
        }
        if (wanted.isNotEmpty()) requestPermissions(wanted.toTypedArray(), REQUEST_PERMISSIONS) else askToCapture()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode != REQUEST_PERMISSIONS) return
        if (sound.isChecked && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            // Android asks for the recording permission to capture other apps' sound.
            sound.isChecked = false
            status.text = "Sound is off: Android needs the recording permission to capture what apps play."
        }
        askToCapture()
    }

    /** Android's own dialog, every time: a projection is never stored or reused. */
    private fun askToCapture() {
        val manager = getSystemService(MediaProjectionManager::class.java)
        startActivityForResult(manager.createScreenCaptureIntent(), REQUEST_CAPTURE)
    }

    @Deprecated("Activity result API without AndroidX")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST_CAPTURE) return
        val target = pending ?: return
        pending = null
        if (resultCode != RESULT_OK || data == null) {
            status.text = "Screen sharing was not allowed on this phone."
            return
        }
        val minutes = stopAfter.text.toString().toIntOrNull()?.takeIf { it in 1..24 * 60 } ?: 0
        val start = Intent(this, ShareService::class.java)
            .setAction(ShareService.ACTION_START)
            .putExtra(ShareService.EXTRA_PROJECTION, data)
            .putExtra(ShareService.EXTRA_SOUND, sound.isChecked)
            .putExtra(ShareService.EXTRA_STOP_AFTER_MIN, minutes)
        startForegroundService(ShareService.putTarget(start, target))
    }

    companion object {
        /**
         * Debug builds only (adb and tests): fill the address field and turn the
         * sound switch on. A release build ignores both, so another app cannot
         * put an address in front of the user. The share still needs every step.
         */
        const val EXTRA_ADDRESS = "address"
        const val EXTRA_SOUND = "sound"
        private const val REQUEST_CAPTURE = 1
        private const val REQUEST_PERMISSIONS = 2
    }
}
