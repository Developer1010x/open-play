package org.openplay.app.webcam

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Bundle
import android.util.Log
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import org.openplay.app.share.AbilitiesState
import org.openplay.app.share.ShareAbilities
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
    private val listener: (AbilitiesState.View) -> Unit = ::show

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle("Use as webcam")
        val p = (16 * resources.displayMetrics.density).toInt()
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(p, p, p, p)
            fitsSystemWindows = true
        }
        indicator = TextView(this).apply {
            text = "Camera on: the computer sees what this camera sees"
            textSize = 18f
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.rgb(0xC6, 0x28, 0x28))
            setPadding(p, p, p, p)
            visibility = View.GONE
        }
        column.addView(indicator)
        status = TextView(this).apply { textSize = 18f }
        column.addView(status)
        column.addView(TextView(this).apply {
            text = "The phone's back camera becomes the computer's webcam while this page is open. " +
                "The person at the computer is asked first."
        })
        start = Button(this).apply {
            text = "Start"
            setOnClickListener { begin() }
        }
        stop = Button(this).apply {
            text = "Stop"
            setOnClickListener { ShareAbilities.current?.stopCamera() }
        }
        column.addView(start)
        column.addView(stop)
        setContentView(column)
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
        if (size == null) {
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
            onFrame = { abilities.cameraFrame(it) },
            onFailed = { abilities.cameraFailed() },
            log = { Log.i("OpenPlayShare", it) },
        )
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
        const val REQUEST_CAMERA = 3
        const val WANT_WIDTH = 1280
        const val WANT_HEIGHT = 720
        const val FPS = 30
        const val BITRATE_KBPS = 2_500
        const val NOT_SHARING = "Share this phone's screen to a computer first; then its camera can be the computer's webcam."
    }
}
