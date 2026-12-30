package org.openplay.app.reach

import android.app.Activity
import android.os.Bundle
import android.text.InputType
import android.view.View
import android.widget.EditText
import android.widget.Switch
import android.widget.TextView
import org.openplay.app.receive.ReceiverController
import org.openplay.app.ui.Kit
import org.openplay.app.ui.TextStyle
import org.openplay.core.reach.ReachSettings
import org.openplay.core.reach.ReachView
import org.openplay.core.reach.ReachWording

/**
 * Reach (#200, EXPERIMENTAL), receiving: the notice, the relay address, an
 * optional STUN server and the switch, which is off at every app start. There is
 * no address filled in by the app. Turned on, the page closes, so that the ID
 * and then the Allow prompt are on the receiver's page. Phone build only: the
 * board does not offer receiving through a relay (verifyBoard*NoCapture checks).
 */
class ReachActivity : Activity() {
    private lateinit var kit: Kit
    private lateinit var relay: EditText
    private lateinit var stun: EditText
    private lateinit var error: TextView
    private lateinit var on: Switch
    private var showing = false

    private val listener: (ReceiverController.State) -> Unit = { state ->
        val running = state as? ReceiverController.State.Running
        showing = true
        on.isEnabled = running != null
        on.isChecked = running != null && running.reach != ReachView.Off
        showing = false
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        kit = Kit(this)
        val column = kit.column()
        column.addView(kit.header(this, "Reach (EXPERIMENTAL)"))
        val card = kit.card()
        card.addView(kit.label(TextStyle.BODY, ReachWording.RECEIVER_NOTICE))
        relay = address("Relay address, for example relay.example.org", ReceiverController.reachRelayTyped)
        stun = address("STUN server, none if empty", ReceiverController.reachStunTyped)
        kit.put(card, relay)
        kit.put(card, stun)
        kit.put(card, kit.label(TextStyle.MUTED, ReachWording.NO_STUN))
        error = kit.label(TextStyle.WARNING).apply { visibility = View.GONE }
        kit.put(card, error)
        on = kit.switch("Turn Reach on").apply {
            // The controller holds the state; nothing restores it over that.
            isSaveEnabled = false
            setOnCheckedChangeListener { _, checked -> if (!showing) turn(checked) }
        }
        kit.put(card, on)
        kit.put(column, card, 16)
        setContentView(kit.page(column))
    }

    private fun address(hint: String, typed: String) = kit.field(hint).apply {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        // Not written to the saved state, which Android may keep on disk, nor offered to autofill.
        isSaveEnabled = false
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
        setText(typed)
    }

    private fun turn(checked: Boolean) {
        if (!checked) {
            ReceiverController.reachOff()
            return
        }
        val settings = try {
            ReachSettings.parse(relay.text.toString(), stun.text.toString())
        } catch (e: IllegalArgumentException) {
            error.text = e.message
            error.visibility = View.VISIBLE
            on.isChecked = false
            return
        }
        ReceiverController.reachOn(settings)
        finish()
    }

    override fun onStart() {
        super.onStart()
        ReceiverController.observe(listener)
    }

    override fun onStop() {
        ReceiverController.unobserve(listener)
        ReceiverController.reachRelayTyped = relay.text.toString()
        ReceiverController.reachStunTyped = stun.text.toString()
        super.onStop()
    }
}
