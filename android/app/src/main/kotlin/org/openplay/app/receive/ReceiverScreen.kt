package org.openplay.app.receive

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.net.ConnectivityManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.Button
import android.widget.CheckBox
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.openplay.BuildConfig
import org.openplay.R
import org.openplay.core.net.QuestionSlot
import org.openplay.core.protocol.GateStatus
import java.net.Inet4Address

/**
 * The receiver's pages, shared by both builds: waiting (name, address, short
 * fingerprint, "Forget remembered devices"), the Allow prompt, the code, and
 * connected. Like the desktop receiver (`window/prompt.rs`): the prompt says the
 * name is the sender's choice, "Remember this device" starts unticked for each
 * prompt, and Allow and Deny work only 800 ms after the prompt appears
 * ([QuestionSlot]). Nothing here answers for the person.
 */
class ReceiverScreen(
    private val activity: Activity,
    private val role: String,
    private val extras: List<Pair<Int, () -> Unit>> = emptyList(),
) {
    private val main = Handler(Looper.getMainLooper())
    private val slot = QuestionSlot()
    private val content = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        setPadding(dp(24), dp(32), dp(24), dp(32))
    }
    val view: View = ScrollView(activity).apply {
        isFillViewport = true
        addView(content, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        // targetSdk 35+ draws edge to edge: keep the pages clear of the status and navigation bars.
        setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            } else {
                @Suppress("DEPRECATION")
                v.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
            }
            insets
        }
    }

    private var remember = false
    private var rememberFor: QuestionSlot.Question? = null
    private var note: String? = null
    private var last: ReceiverController.State = ReceiverController.State.Starting
    private val rearm = Runnable { render(last) }

    val listener: (ReceiverController.State) -> Unit = { render(it) }

    private fun render(state: ReceiverController.State) {
        last = state
        main.removeCallbacks(rearm)
        content.removeAllViews()
        when (state) {
            ReceiverController.State.Starting -> {
                slot.show(GateStatus.Waiting)
                title("Starting…")
            }
            is ReceiverController.State.Failed -> {
                slot.show(GateStatus.Waiting)
                title("OpenPlay cannot receive")
                text(state.reason)
            }
            is ReceiverController.State.Running -> running(state)
        }
        footer()
    }

    private fun running(state: ReceiverController.State.Running) {
        val question = slot.show(state.status)
        if (question != rememberFor) {
            // Each prompt starts unticked; a tick never carries to the next sender.
            remember = false
            rememberFor = question
        }
        when (val status = state.status) {
            is GateStatus.PendingConsent -> prompt(status, question)
            is GateStatus.ShowingCode -> code(status)
            GateStatus.Waiting ->
                if (state.admitted.isNotEmpty()) connected(state) else waiting(state)
        }
        if (question != null && !slot.armed(question)) main.postDelayed(rearm, slot.msUntilArmed() + 20)
    }

    private fun waiting(state: ReceiverController.State.Running) {
        title("Ready to receive")
        big(state.name)
        text("Address: ${addresses().joinToString(", ") { "$it:${state.port}" }.ifEmpty { "no network" }}")
        text("Fingerprint: ${shortFingerprint(state.fingerprint)}")
        text("A computer on this network can find this device in its OpenPlay list.")
        note?.let { text(it) }
        button("Forget remembered devices", enabled = true) {
            ReceiverController.forgetRemembered { ok ->
                note = if (ok) "Remembered devices forgotten: each one needs the code again." else "Could not forget remembered devices."
                render(last)
            }
        }
        for ((label, onClick) in extras) button(activity.getString(label), enabled = true, onClick = onClick)
    }

    private fun prompt(status: GateStatus.PendingConsent, question: QuestionSlot.Question?) {
        title("Allow this device to cast?")
        // The gate has already refused any name with hidden or misleading characters (checkName).
        big(status.senderName, accent = true)
        text("The name is chosen by the sender. Allow only a device you know.")
        content.addView(
            CheckBox(activity).apply {
                text = "Remember this device (no code next time)"
                isChecked = remember
                setOnCheckedChangeListener { _, checked -> remember = checked }
            },
        )
        val armed = slot.armed(question)
        val row = LinearLayout(activity).apply { gravity = Gravity.CENTER }
        row.addView(makeButton("Allow", armed) { answer(status.connection, status.prompt, question, true) })
        row.addView(makeButton("Deny", armed) { answer(status.connection, status.prompt, question, false) })
        content.addView(row)
    }

    private fun answer(connection: Long, prompt: org.openplay.core.protocol.PromptId, question: QuestionSlot.Question?, accept: Boolean) {
        // A tap that arrives before the buttons were armed, or for a question no longer shown, does nothing.
        if (!slot.armed(question)) return
        ReceiverController.decide(connection, prompt, accept, accept && remember)
        remember = false
    }

    private fun code(status: GateStatus.ShowingCode) {
        title("Type this code on ${status.senderName}")
        val code = status.code
        content.addView(
            TextView(activity).apply {
                text = "${code.substring(0, code.length / 2)} ${code.substring(code.length / 2)}"
                textSize = 56f
                typeface = Typeface.MONOSPACE
                setTypeface(typeface, Typeface.BOLD)
                gravity = Gravity.CENTER
                setPadding(0, dp(24), 0, dp(24))
            },
        )
        // As the desktop's Cancel: saying no is never held back.
        button("Cancel", enabled = true) {
            ReceiverController.decide(status.connection, status.prompt, accept = false, remember = false)
        }
    }

    private fun connected(state: ReceiverController.State.Running) {
        title("Connected")
        for (sender in state.admitted) {
            big(sender.displayName, accent = true)
            text("Connected — video comes in a later release.")
            button("End", enabled = true) { ReceiverController.endSession(sender.connection) }
        }
    }

    private fun footer() {
        text("${activity.getString(R.string.app_name)} ${BuildConfig.VERSION_NAME} ($role)", small = true)
    }

    private fun addresses(): List<String> {
        val cm = activity.getSystemService(ConnectivityManager::class.java) ?: return emptyList()
        val props = cm.getLinkProperties(cm.activeNetwork) ?: return emptyList()
        return props.linkAddresses.map { it.address }
            .filter { !it.isLoopbackAddress && !it.isLinkLocalAddress }
            .sortedBy { if (it is Inet4Address) 0 else 1 }
            .map { a -> a.hostAddress?.let { if (a is Inet4Address) it else "[$it]" } ?: "" }
            .filter { it.isNotEmpty() }
    }

    private fun title(s: String) = content.addView(
        TextView(activity).apply {
            text = s
            textSize = 24f
            setTypeface(typeface, Typeface.BOLD)
            gravity = Gravity.CENTER
            setPadding(0, 0, 0, dp(16))
        },
    )

    private fun big(s: String, accent: Boolean = false) = content.addView(
        TextView(activity).apply {
            text = s
            textSize = 26f
            setTypeface(typeface, Typeface.BOLD)
            if (accent) setTextColor(Color.rgb(0x3d, 0x8b, 0xfd))
            gravity = Gravity.CENTER
            setPadding(0, dp(8), 0, dp(8))
        },
    )

    private fun text(s: String, small: Boolean = false) = content.addView(
        TextView(activity).apply {
            text = s
            textSize = if (small) 12f else 16f
            gravity = Gravity.CENTER
            setPadding(0, dp(4), 0, dp(4))
        },
    )

    private fun button(label: String, enabled: Boolean, onClick: () -> Unit) =
        content.addView(makeButton(label, enabled, onClick))

    private fun makeButton(label: String, enabled: Boolean, onClick: () -> Unit) =
        Button(activity).apply {
            text = label
            isEnabled = enabled
            minimumWidth = dp(140)
            minimumHeight = dp(48)
            setOnClickListener { onClick() }
        }

    private fun dp(v: Int) = (v * activity.resources.displayMetrics.density).toInt()

    companion object {
        /** The first and last four bytes, enough to compare by eye with a sender. */
        fun shortFingerprint(fp: String): String {
            val parts = fp.split(':')
            return if (parts.size <= 8) fp else parts.take(4).joinToString(":") + " … " + parts.takeLast(4).joinToString(":")
        }
    }
}
