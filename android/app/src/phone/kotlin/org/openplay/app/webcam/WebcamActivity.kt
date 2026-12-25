package org.openplay.app.webcam

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Bundle
import android.util.Log
import android.view.View
import android.widget.Button
import android.widget.TextView
import org.openplay.app.share.AbilitiesState
import org.openplay.app.share.ShareAbilities
import org.openplay.app.ui.ButtonStyle
import org.openplay.app.ui.Kit
import org.openplay.app.ui.TextStyle
import org.openplay.core.camera.ParamException
import org.openplay.core.camera.StreamParams

/**
 * "Use as webcam" (Camera Link, #191), phone build only, during a share. The
 * CAMERA permission is asked for only when the person taps Start; the
 * computer's person must then allow it, and the camera opens only after the
 * computer says it started. While the camera is open a red bar says so, with
 * Stop. Leaving the page stops the webcam: the camera never runs behind
 * another screen.
 */
class WebcamActivity : Activity() {
    private lateinit var status: TextView
    private lateinit var indicator: TextView
    private lateinit var start: Button
    private lateinit var stop: Button
    private var picked: PhoneCamera? = null

    /** The camera of the webcam this page started. */
    private var capture: CameraEncoder? = null
    private val listener: (AbilitiesState.View) -> Unit = ::show

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle("Use as webcam")
        val cameras = CameraEncoder.cameras(this)
        val saved = savedInstanceState?.getString(CAMERA)
        picked = cameras.firstOrNull { it.id == saved } ?: cameras.firstOrNull { it.label.startsWith("Back") } ?: cameras.firstOrNull()
        val kit = Kit(this)
        val column = kit.column()
        column.addView(kit.header(this, "Use as webcam"))
        indicator = kit.label(TextStyle.BODY).apply {
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.rgb(0xC6, 0x28, 0x28))
            val p = kit.dp(16)
            setPadding(p, p, p, p)
            visibility = View.GONE
        }
        kit.put(column, indicator, 16)
        val card = kit.card()
        status = kit.label(TextStyle.BODY)
        card.addView(status)
        kit.put(
            card,
            kit.label(
                TextStyle.MUTED,
                "This camera becomes the computer's webcam while this page is open. " +
                    "The person at the computer is asked first.",
            ),
        )
        if (cameras.size > 1) {
            kit.put(card, kit.label(TextStyle.SECTION, "Camera"))
            kit.put(card, kit.choice(cameras.map { it.label }, cameras.indexOf(picked)) { pick(cameras[it]) }, 8)
        }
        start = kit.button("Start", ButtonStyle.PRIMARY) { begin() }
        stop = kit.button("Stop", ButtonStyle.DANGER) { ShareAbilities.current?.stopCamera() }
        val buttons = kit.row()
        kit.share(buttons, start)
        kit.share(buttons, stop)
        kit.put(card, buttons)
        kit.put(column, card, 16)
        setContentView(kit.page(column))
    }

    override fun onStart() {
        super.onStart()
        AbilitiesState.observe(listener)
    }

    override fun onStop() {
        AbilitiesState.unobserve(listener)
        ShareAbilities.current?.stopCamera()
        super.onStop()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(CAMERA, picked?.id)
    }

    private fun pick(camera: PhoneCamera) {
        picked = camera
        capture?.use(camera.id)
        show(AbilitiesState.view)
    }

    private fun begin() {
        if (ShareAbilities.current == null) {
            status.text = NOT_SHARING
            return
        }
        // Asked only now, when the person starts it.
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST_CAMERA)
            return
        }
        val abilities = ShareAbilities.current ?: return
        val size = CameraEncoder.pickSize(this, WANT_WIDTH, WANT_HEIGHT)
        val camera = picked
        if (size == null || camera == null) {
            status.text = "This phone has no camera that can be used."
            return
        }
        val params = try {
            StreamParams.of("h264", size.width.toLong(), size.height.toLong(), FPS.toLong(), BITRATE_KBPS.toLong())
        } catch (e: ParamException) {
            status.text = "This camera's picture size cannot be sent."
            return
        }
        val capture = CameraEncoder(
            this,
            camera.id,
            onFrame = { abilities.cameraFrame(it) },
            onFailed = { abilities.cameraFailed() },
            log = { Log.i("OpenPlayShare", it) },
        )
        this.capture = capture
        abilities.askCamera(params, capture)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode != REQUEST_CAMERA) return
        if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
            begin()
        } else {
            status.text = "The webcam needs the camera permission."
        }
    }

    private fun show(v: AbilitiesState.View) {
        indicator.text = "Camera on (${picked?.label}): the computer sees what it sees"
        indicator.visibility = if (v.cameraOn) View.VISIBLE else View.GONE
        status.text = when {
            !v.available && ShareAbilities.current == null -> NOT_SHARING
            !v.available -> "This computer cannot use the phone as a webcam."
            v.cameraText.isNotEmpty() -> v.cameraText
            v.note != null -> v.note
            else -> "Tap Start to ask the computer."
        }
        start.isEnabled = v.available && v.camera == AbilitiesState.Phase.OFF && !v.cameraOn
        stop.isEnabled = v.camera != AbilitiesState.Phase.OFF || v.cameraOn
    }

    private companion object {
        const val CAMERA = "camera"
        const val REQUEST_CAMERA = 3
        const val WANT_WIDTH = 1280
        const val WANT_HEIGHT = 720
        const val FPS = 30
        const val BITRATE_KBPS = 2_500
        const val NOT_SHARING = "Share this phone's screen to a computer first; then its camera can be the computer's webcam."
    }
}
