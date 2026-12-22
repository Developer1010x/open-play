package org.openplay.app.share

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.graphics.Color
import android.os.Bundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import org.openplay.core.input.Touch

/**
 * "Control the computer" (#199), phone build only, during a share: a touchpad
 * (one finger moves the pointer, a tap clicks, a long press drags, two fingers
 * scroll) and a keyboard field, sent through the `input` channel once the
 * computer allowed it. Asking is the person's tap on "Ask to control"; leaving
 * the page stops control and releases everything on the computer.
 */
class ControlActivity : Activity() {
    private lateinit var status: TextView
    private lateinit var ask: Button
    private lateinit var stop: Button
    private lateinit var pad: Pad
    private lateinit var keys: EditText
    private val listener: (AbilitiesState.View) -> Unit = ::show

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle("Control the computer")
        val dp = resources.displayMetrics.density
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val p = (16 * dp).toInt()
            setPadding(p, p, p, p)
            fitsSystemWindows = true
        }
        status = TextView(this).apply { textSize = 18f }
        column.addView(status)
        val buttons = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        ask = Button(this).apply {
            text = "Ask to control"
            setOnClickListener {
                val a = ShareAbilities.current ?: return@setOnClickListener run { status.text = NOT_SHARING }
                a.padSize(pad.width, pad.height)
                a.askInput()
            }
        }
        stop = Button(this).apply {
            text = "Stop"
            setOnClickListener { ShareAbilities.current?.stopInput() }
        }
        buttons.addView(ask)
        buttons.addView(stop)
        column.addView(buttons)
        column.addView(TextView(this).apply {
            text = "One finger moves the pointer, a tap clicks, hold to drag, two fingers scroll."
        })
        pad = Pad(this).apply {
            contentDescription = "Touchpad"
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f)
        }
        column.addView(pad)
        keys = EditText(this).apply {
            hint = "Type here to type on the computer"
            // No suggestions and no learning: what is typed goes to the computer only.
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
                InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
            imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            addTextChangedListener(Typing())
            setOnKeyListener { _, code, event ->
                if (event.action != KeyEvent.ACTION_DOWN) return@setOnKeyListener false
                when (code) {
                    KeyEvent.KEYCODE_DEL -> send(TypedKeys.tap(TypedKeys.KEY_BACKSPACE))
                    KeyEvent.KEYCODE_ENTER -> send(TypedKeys.tap(TypedKeys.KEY_ENTER))
                    else -> return@setOnKeyListener false
                }
                true
            }
        }
        column.addView(keys)
        val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        row.addView(Button(this).apply {
            text = "Backspace"
            setOnClickListener { send(TypedKeys.tap(TypedKeys.KEY_BACKSPACE)) }
        })
        row.addView(Button(this).apply {
            text = "Enter"
            setOnClickListener { send(TypedKeys.tap(TypedKeys.KEY_ENTER)) }
        })
        column.addView(row)
        setContentView(column)
    }

    override fun onStart() {
        super.onStart()
        AbilitiesState.observe(listener)
    }

    /** Leaving the page gives the computer's controls back. */
    override fun onStop() {
        AbilitiesState.unobserve(listener)
        ShareAbilities.current?.stopInput()
        super.onStop()
    }

    private fun show(v: AbilitiesState.View) {
        val on = v.input == AbilitiesState.Phase.ON
        status.text = when {
            !v.available && ShareAbilities.current == null -> NOT_SHARING
            !v.available -> "This computer cannot be controlled from the phone."
            v.inputText.isNotEmpty() -> v.inputText
            else -> "Ask the computer to let this phone control it."
        }
        ask.isEnabled = v.available && v.input == AbilitiesState.Phase.OFF
        stop.isEnabled = v.input != AbilitiesState.Phase.OFF
        pad.isEnabled = on
        pad.setBackgroundColor(if (on) Color.rgb(0x30, 0x40, 0x50) else Color.rgb(0x90, 0x90, 0x90))
        keys.isEnabled = on
    }

    private fun send(events: List<Pair<Int, Boolean>>) {
        val a = ShareAbilities.current ?: return
        for ((code, pressed) in events) a.key(code, pressed)
    }

    /** Each character typed goes as keys, then the field is emptied again. */
    private inner class Typing : TextWatcher {
        private var clearing = false

        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}

        override fun onTextChanged(s: CharSequence, start: Int, before: Int, count: Int) {
            if (clearing) return
            if (count == 0 && before > 0) {
                repeat(before) { send(TypedKeys.tap(TypedKeys.KEY_BACKSPACE)) }
                return
            }
            for (c in s.subSequence(start, start + count)) send(TypedKeys.forChar(c))
        }

        override fun afterTextChanged(s: Editable) {
            if (clearing || s.isEmpty()) return
            clearing = true
            s.clear()
            clearing = false
        }
    }

    /** The touchpad: every pointer as a [Touch], in view pixels. */
    private class Pad(context: Context) : View(context) {
        init {
            isFocusable = true
            setBackgroundColor(Color.GRAY)
        }

        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            ShareAbilities.current?.padSize(w, h)
        }

        @SuppressLint("ClickableViewAccessibility") // A touchpad has no click to perform.
        override fun onTouchEvent(e: MotionEvent): Boolean {
            if (!isEnabled) return false
            val a = ShareAbilities.current ?: return false
            val i = e.actionIndex
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN ->
                    a.touch(Touch.Down(e.getPointerId(i), e.getX(i).toDouble(), e.getY(i).toDouble()))
                MotionEvent.ACTION_MOVE -> for (p in 0 until e.pointerCount) {
                    a.touch(Touch.Move(e.getPointerId(p), e.getX(p).toDouble(), e.getY(p).toDouble()))
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> a.touch(Touch.Up(e.getPointerId(i)))
                MotionEvent.ACTION_CANCEL -> a.touch(Touch.Cancel)
            }
            return true
        }
    }

    private companion object {
        const val NOT_SHARING = "Share this phone's screen to a computer first; then it can be controlled from here."
    }
}
