package org.openplay.app.ui

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Build
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView

/** The desktop app's colours (`crates/ui/openplay-ui/src/lib.rs`). */
object Palette {
    val BACKGROUND = Color.rgb(15, 17, 23)
    val SURFACE = Color.rgb(25, 28, 37)
    val RAISED = Color.rgb(38, 43, 56)
    val BORDER = Color.rgb(45, 50, 64)
    val TEXT = Color.rgb(232, 234, 240)
    val MUTED = Color.rgb(143, 150, 168)
    val ACCENT = Color.rgb(61, 132, 255)

    /** Behind white text: darker than [ACCENT], for a contrast above 4.5. */
    val ACCENT_FILL = Color.rgb(42, 111, 232)
    val SUCCESS = Color.rgb(117, 240, 232)
    val WARNING = Color.rgb(253, 222, 110)
    val DANGER = Color.rgb(255, 79, 26)
}

/** The text styles of the pages: size in sp, colour, and whether bold, monospace or centred. */
enum class TextStyle(
    val sp: Float,
    val color: Int,
    val bold: Boolean = false,
    val mono: Boolean = false,
    val centre: Boolean = false,
    /** At most this many lines; 0 for no limit. */
    val maxLines: Int = 0,
    /** One line that loses its beginning, not its end: a host's end says whose it is. */
    val keepsEnd: Boolean = false,
) {
    TITLE(24f, Palette.TEXT, bold = true),
    NAME(30f, Palette.TEXT, bold = true),
    ACCENT_NAME(28f, Palette.ACCENT, bold = true),
    SECTION(14f, Palette.MUTED, bold = true),
    BODY(16f, Palette.TEXT),
    MUTED(14f, Palette.MUTED),
    GOOD(16f, Palette.SUCCESS, bold = true),
    WARNING(16f, Palette.WARNING, bold = true),
    MONO(14f, Palette.TEXT, mono = true),
    /** A link on a question: a few lines, so the buttons stay near. */
    LINK(14f, Palette.TEXT, mono = true, maxLines = 6),
    /** The host again, directly above the buttons that answer for it. */
    HOST_AT_ANSWER(16f, Palette.ACCENT, bold = true, keepsEnd = true),
    CODE(60f, Palette.TEXT, bold = true, mono = true, centre = true),
    /** A Reach ID: 13 characters in one line on a small phone. */
    REACH_ID(28f, Palette.TEXT, bold = true, mono = true, centre = true),
}

/** A button's look: the main action (filled with the accent), an ordinary one, or one in the danger colour. */
enum class ButtonStyle { PRIMARY, SECONDARY, DANGER }

/** Views in the app's one look. Platform widgets only, no library. */
class Kit(private val context: Context) {
    /** [v] dp in pixels on this screen. */
    fun dp(v: Int) = (v * context.resources.displayMetrics.density).toInt()

    /** Room for two columns side by side. */
    val wide: Boolean get() = context.resources.configuration.screenWidthDp >= WIDE_DP

    /** A text view in [style], showing [s]. */
    fun label(style: TextStyle, s: CharSequence = "") = TextView(context).apply {
        text = s
        textSize = style.sp
        setTextColor(style.color)
        typeface = Typeface.create(if (style.mono) Typeface.MONOSPACE else Typeface.DEFAULT, if (style.bold) Typeface.BOLD else Typeface.NORMAL)
        if (style.centre) gravity = Gravity.CENTER
        setLineSpacing(0f, 1.15f)
        if (style.maxLines > 0) {
            maxLines = style.maxLines
            ellipsize = TextUtils.TruncateAt.END
        }
        if (style.keepsEnd) {
            isSingleLine = true
            ellipsize = TextUtils.TruncateAt.START
        }
    }

    /** A button in [style]; [onClick] runs on a tap. */
    fun button(label: String, style: ButtonStyle = ButtonStyle.SECONDARY, onClick: () -> Unit = {}) = Button(context).apply {
        text = label
        isAllCaps = false
        textSize = 16f
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(52)
        minimumHeight = dp(52)
        stateListAnimator = null
        setPadding(dp(20), dp(10), dp(20), dp(10))
        val fill = when (style) {
            ButtonStyle.PRIMARY -> Palette.ACCENT_FILL
            ButtonStyle.SECONDARY, ButtonStyle.DANGER -> Palette.RAISED
        }
        val ink = when (style) {
            ButtonStyle.PRIMARY -> Color.WHITE
            ButtonStyle.SECONDARY -> Palette.TEXT
            ButtonStyle.DANGER -> Palette.DANGER
        }
        setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()), intArrayOf(Palette.MUTED, ink)))
        background = pressable(rounded(fill, 12))
        setOnClickListener { onClick() }
    }

    /** A card: its children one under another. */
    fun card() = stack().apply {
        background = rounded(Palette.SURFACE, 16, Palette.BORDER)
        setPadding(dp(20), dp(18), dp(20), dp(18))
    }

    fun stack() = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }

    /** A horizontal layout with its children centred vertically. */
    fun row() = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    /** A text field in the app's look, with [hintText] shown while it is empty. */
    fun field(hintText: String) = EditText(context).apply {
        hint = hintText
        textSize = 16f
        setTextColor(Palette.TEXT)
        setHintTextColor(Palette.MUTED)
        minHeight = dp(52)
        background = rounded(Palette.BACKGROUND, 12, Palette.BORDER)
        setPadding(dp(16), dp(10), dp(16), dp(10))
    }

    fun switch(label: CharSequence) = Switch(context).apply {
        text = label
        textSize = 16f
        setTextColor(Palette.TEXT)
        minHeight = dp(52)
    }

    fun check(label: String) = CheckBox(context).apply {
        text = label
        textSize = 16f
        setTextColor(Palette.TEXT)
        minHeight = dp(48)
    }

    /** One of a few, side by side; [onPick] gets the place of the one the person tapped. */
    fun choice(labels: List<String>, picked: Int, onPick: (Int) -> Unit) = RadioGroup(context).apply {
        orientation = LinearLayout.HORIZONTAL
        background = rounded(Palette.BACKGROUND, 12, Palette.BORDER)
        // The page keeps what was picked: made-up view ids must not restore another.
        isSaveFromParentEnabled = false
        labels.forEachIndexed { i, label ->
            val option = RadioButton(context).apply {
                text = label
                textSize = 16f
                typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
                gravity = Gravity.CENTER
                minHeight = dp(52)
                buttonDrawable = null
                val checked = intArrayOf(android.R.attr.state_checked)
                setTextColor(ColorStateList(arrayOf(checked, intArrayOf()), intArrayOf(Color.WHITE, Palette.MUTED)))
                background = StateListDrawable().apply { addState(checked, rounded(Palette.ACCENT_FILL, 12)) }
                setOnClickListener { onPick(i) }
            }
            addView(option, RadioGroup.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            if (i == picked) check(option.id)
        }
    }

    /** A page's title with a way back: the theme has no action bar. */
    fun header(activity: Activity, title: CharSequence) = row().apply {
        addView(
            button("‹") { activity.finish() }.apply {
                contentDescription = "Back"
                textSize = 24f
                setPadding(0, 0, 0, 0)
                minWidth = dp(52)
                minimumWidth = dp(52)
            },
            LinearLayout.LayoutParams(dp(52), dp(52)),
        )
        addView(label(TextStyle.TITLE, title).apply { setPadding(dp(16), 0, 0, 0) }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
    }

    /** Adds [v] at full width, [gap] dp under the view before it. */
    fun put(into: LinearLayout, v: View, gap: Int = 12) = into.addView(v, below(gap))

    /** Layout parameters for a full-width view, [gap] dp under the view before it. */
    fun below(gap: Int) = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(gap) }

    /** Adds [v] to a row, sharing its width equally. */
    fun share(into: LinearLayout, v: View, gap: Int = 12) = into.addView(
        v,
        LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { if (into.childCount > 0) marginStart = dp(gap) },
    )

    /**
     * A scrolling page: [column] in the middle, never wider than is good to
     * read, clear of the system bars (targetSdk 35+ draws edge to edge).
     */
    fun page(column: View): ScrollView = ScrollView(context).apply {
        isFillViewport = true
        setBackgroundColor(Palette.BACKGROUND)
        clipToPadding = false
        addView(column, android.widget.FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL))
        clearOfBars(this)
    }

    /** Pads [v] by the system bars and the keyboard. */
    fun clearOfBars(v: View) = v.setOnApplyWindowInsetsListener { view, insets ->
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
        } else {
            @Suppress("DEPRECATION")
            view.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
        }
        insets
    }

    /** The column a [page] holds. */
    fun column() = Column(context, this).apply {
        orientation = LinearLayout.VERTICAL
        // Takes the first focus, so that no text field opens the keyboard by itself.
        isFocusableInTouchMode = true
        setPadding(dp(20), dp(24), dp(20), dp(24))
    }

    /** The column of a page: never wider than its limit, which is larger while [twoColumns] is on. */
    class Column(context: Context, private val kit: Kit) : LinearLayout(context) {
        /** The page shows two columns: it may be wider. */
        var twoColumns = false
            set(on) {
                if (field != on) requestLayout()
                field = on
            }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val most = kit.dp(if (twoColumns) WIDE_COLUMN_DP else COLUMN_DP)
            val width = MeasureSpec.getSize(widthMeasureSpec).coerceAtMost(most)
            super.onMeasure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), heightMeasureSpec)
        }
    }

    private fun rounded(fill: Int, radius: Int, border: Int? = null) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dp(radius).toFloat()
        if (border != null) setStroke(dp(1), border)
    }

    private fun pressable(shape: Drawable) = RippleDrawable(ColorStateList.valueOf(Color.argb(0x40, 255, 255, 255)), shape, null)

    private companion object {
        const val WIDE_DP = 840
        const val COLUMN_DP = 600
        const val WIDE_COLUMN_DP = 1040
    }
}

/**
 * What a page shows, as a description. [Kit.show] changes only the views that
 * differ, so a state that comes several times a second (a transfer's progress)
 * neither rebuilds the page nor takes a button away under a finger.
 */
sealed class Node {
    /** Two nodes of equal shape can share a view; what else differs is updated in it. */
    abstract val shape: Any

    /** A line of text in [style]. */
    class Text(val style: TextStyle, val text: String) : Node() {
        override val shape get() = style
    }

    /** [key]: whose button it is. Another key is another button, so a press never moves to it. */
    class Action(
        val label: String,
        val style: ButtonStyle = ButtonStyle.SECONDARY,
        val enabled: Boolean = true,
        val key: Any? = null,
        val viewId: Int = View.NO_ID,
        /** It grants or sends something: taps through another app's window over it are dropped. */
        val guarded: Boolean = false,
        val onClick: () -> Unit,
    ) : Node() {
        override val shape get() = listOf(label, style, key)
    }

    /** A tick box; [key] says whose it is, as for [Action]. */
    class Check(val label: String, val checked: Boolean, val key: Any?, val onChange: (Boolean) -> Unit) : Node() {
        override val shape get() = listOf(label, key)
    }

    /**
     * A view the page owns and keeps, such as a box with typed text. [view]
     * gives the same one each time; [key] says which it is, as for [Action].
     */
    class Custom(val key: Any, val view: () -> View) : Node() {
        override val shape get() = key
    }

    /** How a [Group] holds its children: in a card, one under another, or side by side. */
    enum class Kind { CARD, STACK, ROW }

    /** Several nodes laid out together as [kind]. */
    class Group(val kind: Kind, val children: List<Node>) : Node() {
        constructor(kind: Kind, vararg children: Node) : this(kind, children.toList())

        override val shape get() = kind
    }
}

/** Makes [into] show [nodes], keeping every view whose node has the same shape. */
fun Kit.show(into: LinearLayout, nodes: List<Node>, row: Boolean = false) {
    for ((i, node) in nodes.withIndex()) {
        val old = into.getChildAt(i)
        if (old != null && old.tag == tagOf(node)) {
            update(old, node)
            continue
        }
        val made = make(node).apply { tag = tagOf(node) }
        update(made, node)
        if (old != null) into.removeViewAt(i)
        val lp = if (row) {
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { if (i > 0) marginStart = dp(12) }
        } else {
            below(if (i == 0) 0 else 12)
        }
        into.addView(made, i, lp)
    }
    if (into.childCount > nodes.size) into.removeViews(nodes.size, into.childCount - nodes.size)
}

private fun tagOf(node: Node): Any = node.javaClass to node.shape

private fun Kit.make(node: Node): View = when (node) {
    is Node.Text -> label(node.style)
    is Node.Action -> button(node.label, node.style)
    is Node.Check -> check(node.label)
    is Node.Custom -> node.view().also { (it.parent as? ViewGroup)?.removeView(it) }
    is Node.Group -> when (node.kind) {
        Node.Kind.CARD -> card()
        Node.Kind.STACK -> stack()
        Node.Kind.ROW -> row().apply { gravity = Gravity.TOP }
    }
}

private fun Kit.update(v: View, node: Node) {
    when (node) {
        is Node.Text -> (v as TextView).let { if (it.text.toString() != node.text) it.text = node.text }
        is Node.Action -> {
            v.id = node.viewId
            v.isEnabled = node.enabled
            v.filterTouchesWhenObscured = node.guarded
            v.setOnClickListener { node.onClick() }
        }
        is Node.Check -> (v as CheckBox).let {
            it.setOnCheckedChangeListener(null)
            it.isChecked = node.checked
            it.setOnCheckedChangeListener { _, on -> node.onChange(on) }
        }
        is Node.Custom -> {}
        is Node.Group -> show(v as LinearLayout, node.children, row = node.kind == Node.Kind.ROW)
    }
}
