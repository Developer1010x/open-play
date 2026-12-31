package org.openplay.app.ui

import android.content.Context
import android.text.Editable
import android.text.InputFilter
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.LinearLayout
import org.openplay.core.links.pickup.LinkCheck
import org.openplay.core.links.pickup.MAX_LINK_CHARS
import org.openplay.core.links.pickup.validateLink

/**
 * The box a link is typed or pasted into, with "Send link" (Pick Up). Nothing
 * is filled in by the app and nothing reads the clipboard: a paste is the
 * person's own. The text is in no saved state, not offered to autofill, and the
 * keyboard is asked not to learn it. The button works only for a link the check
 * accepts; a press hands the text to [onSend] and empties the box. The
 * keyboard can cover the button, so its own action key is "Send" and does the
 * same.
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
        imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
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
        field.setOnEditorActionListener { v, actionId, _ ->
            if (actionId != EditorInfo.IME_ACTION_SEND) return@setOnEditorActionListener false
            // A link the check refuses keeps the keyboard up, with the reason in the box.
            if (press()) context.getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(v.windowToken, 0)
            true
        }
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

    /** Hands on the link if the check accepts it. Returns whether it did. */
    private fun press(): Boolean {
        val typed = field.text.toString().trim()
        if (validateLink(typed) !is LinkCheck.Ok) return false
        forget()
        onSend(typed)
        return true
    }

    /** Something is typed or pasted and not sent. */
    fun holdsText(): Boolean = field.text.isNotEmpty()

    /** Empties the box. */
    fun forget() = field.text.clear()
}
