package org.openplay.app.ui

import android.content.Context
import android.text.Editable
import android.text.InputFilter
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import org.openplay.core.links.pickup.LinkCheck
import org.openplay.core.links.pickup.MAX_LINK_CHARS
import org.openplay.core.links.pickup.validateLink

/**
 * The box a link is typed or pasted into, with "Send link" (Pick Up). Nothing
 * is filled in by the app and nothing reads the clipboard: a paste is the
 * person's own. The text is in no saved state, not offered to autofill, and the
 * keyboard is asked not to learn it. The button works only for a link the check
 * accepts; a press hands the text to [onSend] and empties the box.
 */
class LinkEntry(
    context: Context,
    kit: Kit,
    /** Told whether the box holds text, each time it changes. */
    private val onHolds: (Boolean) -> Unit,
    private val onSend: (String) -> Unit,
) {
    private val field = kit.field("https://").apply {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        isSingleLine = true
        isSaveEnabled = false
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
        // One more than allowed: a link that is too long is refused, never cut to another link.
        filters = arrayOf(InputFilter.LengthFilter(MAX_LINK_CHARS + 1))
    }
    private val refusal = kit.label(TextStyle.WARNING).apply { visibility = View.GONE }
    private val send = kit.button("Send link", ButtonStyle.PRIMARY) { press() }.apply {
        isEnabled = false
        filterTouchesWhenObscured = true
    }

    /** The box, the reason a link cannot be sent, and the button. */
    val view: LinearLayout = kit.stack().also {
        it.addView(field)
        it.addView(refusal)
        kit.put(it, send, 8)
    }

    init {
        field.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence, start: Int, count: Int, after: Int) = Unit

            override fun onTextChanged(s: CharSequence, start: Int, before: Int, count: Int) = Unit

            override fun afterTextChanged(s: Editable) {
                onHolds(s.isNotEmpty())
                check(s.toString().trim())
            }
        })
    }

    private fun check(typed: String) {
        val result = validateLink(typed)
        send.isEnabled = result is LinkCheck.Ok
        val why = (result as? LinkCheck.Refused)?.error?.reason?.takeIf { typed.isNotEmpty() }
        refusal.text = why?.let { "This cannot be sent: $it." }.orEmpty()
        refusal.visibility = if (why == null) View.GONE else View.VISIBLE
    }

    private fun press() {
        val typed = field.text.toString().trim()
        if (validateLink(typed) !is LinkCheck.Ok) return
        forget()
        onSend(typed)
    }

    /** Something is typed or pasted and not sent. */
    fun holdsText(): Boolean = field.text.isNotEmpty()

    /** Empties the box. */
    fun forget() = field.text.clear()
}
