package org.openplay.core.input

import org.openplay.core.abilities.InputEvent
import kotlin.math.hypot
import kotlin.math.min

/**
 * Where the computer's picture is drawn in the view, in view pixels
 * (`docs/android-receiver-design.md`, 8.2). The letterbox bars around it are
 * not the computer's screen.
 */
class ContentRect(val left: Double, val top: Double, val width: Double, val height: Double) {
    init {
        require(width > 0 && height > 0 && left.isFinite() && top.isFinite()) { "empty picture" }
    }

    val right: Double get() = left + width
    val bottom: Double get() = top + height

    /** Whether a view point is on the picture, edges included. */
    fun contains(x: Double, y: Double): Boolean = x in left..right && y in top..bottom

    internal fun clampX(x: Double): Double = x.coerceIn(left, right)
    internal fun clampY(y: Double): Double = y.coerceIn(top, bottom)

    override fun toString(): String = "ContentRect($left, $top, $width x $height)"

    companion object {
        /**
         * The frame [frameW] x [frameH] fitted, centred, into the view
         * [viewW] x [viewH]: `s = min(Vw/Fw, Vh/Fh)`.
         */
        fun letterbox(viewW: Double, viewH: Double, frameW: Double, frameH: Double): ContentRect {
            require(viewW > 0 && viewH > 0 && frameW > 0 && frameH > 0) { "empty view or frame" }
            val s = min(viewW / frameW, viewH / frameH)
            val w = frameW * s
            val h = frameH * s
            return ContentRect((viewW - w) / 2, (viewH - h) / 2, w, h)
        }
    }
}

/** One touch report from the view, in view pixels. [id] is the pointer id. */
sealed interface Touch {
    /** A finger touched the view at ([x], [y]). */
    class Down(val id: Int, val x: Double, val y: Double) : Touch

    /** A finger moved to ([x], [y]). */
    class Move(val id: Int, val x: Double, val y: Double) : Touch

    /** A finger was lifted. */
    class Up(val id: Int) : Touch

    /** The system took the gesture away (Android's ACTION_CANCEL). */
    object Cancel : Touch
}

/**
 * Trackpad mode (#199, step 1): touch on the picture becomes the existing
 * relative events, with no absolute position on the wire.
 *
 * - One finger dragged moves the pointer by the finger's motion times [gain].
 * - A tap (lifted within [longPressMs], never past [slopPx]) is a left click.
 * - A finger held still for [longPressMs] presses the left button; dragging
 *   then drags, and lifting releases it.
 * - Two fingers dragged scroll by their mean motion. Their lifting clicks nothing.
 * - A third finger is ignored. A touch that starts on the letterbox bars is
 *   ignored; one that drags out is held at the edge.
 *
 * Motion and scroll are merged and given out at most once per [sampleMs]
 * (at most about 60 a second, far below the host's [InputLimits.MOTION_BUDGET]),
 * each axis cut to the host's per-event clamp. Every function takes the time
 * now from the caller; nothing here reads a clock. Gives events only: whether
 * they are sent is [TouchControl]'s decision.
 */
class TouchTrackpad(
    picture: ContentRect,
    private val gain: Double = 1.0,
    private val slopPx: Double = 24.0,
    private val longPressMs: Long = 500,
    private val sampleMs: Long = 17,
) {
    init {
        require(gain > 0 && gain.isFinite() && slopPx >= 0 && longPressMs > 0 && sampleMs > 0)
    }

    var picture: ContentRect = picture
        private set

    private enum class Mode { NONE, POINTER, SCROLL, DONE }

    private var mode = Mode.NONE
    private val fingers = LinkedHashMap<Int, DoubleArray>()
    private var primary = 0
    private var startX = 0.0
    private var startY = 0.0
    private var downAt = 0L
    private var moved = false
    private var buttonHeld = false
    private var pendX = 0.0
    private var pendY = 0.0
    private var lastFlush = Long.MIN_VALUE

    /** True while the left button was given out as pressed and not yet released. */
    val holdsButton: Boolean get() = buttonHeld

    /** The events one touch report gives, in order. Often none. */
    fun onTouch(touch: Touch, now: Long): List<InputEvent> {
        val out = ArrayList<InputEvent>(3)
        when (touch) {
            is Touch.Down -> down(touch, now, out)
            is Touch.Move -> move(touch, now, out)
            is Touch.Up -> up(touch.id, now, out)
            Touch.Cancel -> abandon(out)
        }
        return out
    }

    /** Call often (a frame timer): gives out merged motion and starts a long press. */
    fun tick(now: Long): List<InputEvent> {
        val out = ArrayList<InputEvent>(2)
        if (mode == Mode.POINTER && !moved && !buttonHeld && now - downAt >= longPressMs) {
            flush(now, true, out)
            buttonHeld = true
            out.add(InputEvent.Button(InputLimits.BTN_LEFT, true))
        }
        flush(now, false, out)
        return out
    }

    /**
     * The picture moved (rotation, resize, zoom). A gesture in progress is
     * cancelled with a release, never remapped mid-gesture (design 8.2).
     */
    fun layoutChanged(rect: ContentRect): List<InputEvent> {
        picture = rect
        return cancel()
    }

    /**
     * Ends the gesture now: drops merged motion, gives the release of a held
     * button, and ignores the fingers still down until all are lifted.
     */
    fun cancel(): List<InputEvent> = ArrayList<InputEvent>(1).also { abandon(it) }

    /** Forgets everything with nothing given out: for a link that is gone. */
    fun reset() {
        fingers.clear()
        mode = Mode.NONE
        buttonHeld = false
        pendX = 0.0
        pendY = 0.0
    }

    private fun abandon(out: MutableList<InputEvent>) {
        pendX = 0.0
        pendY = 0.0
        if (buttonHeld) {
            buttonHeld = false
            out.add(InputEvent.Button(InputLimits.BTN_LEFT, false))
        }
        mode = if (fingers.isEmpty()) Mode.NONE else Mode.DONE
    }

    private fun down(t: Touch.Down, now: Long, out: MutableList<InputEvent>) {
        if (!t.x.isFinite() || !t.y.isFinite()) return
        when (mode) {
            Mode.NONE -> {
                if (!picture.contains(t.x, t.y)) {
                    // The bars are not the computer's screen: ignore this whole gesture.
                    fingers[t.id] = doubleArrayOf(t.x, t.y)
                    mode = Mode.DONE
                    return
                }
                fingers[t.id] = doubleArrayOf(t.x, t.y)
                mode = Mode.POINTER
                primary = t.id
                startX = t.x
                startY = t.y
                downAt = now
                moved = false
                pendX = 0.0
                pendY = 0.0
            }
            Mode.POINTER -> {
                fingers[t.id] = doubleArrayOf(picture.clampX(t.x), picture.clampY(t.y))
                if (buttonHeld) return // a drag goes on with one finger; the second is ignored
                flush(now, true, out)
                mode = Mode.SCROLL
            }
            // A third finger, or a finger during an ignored gesture: tracked, never used.
            Mode.SCROLL, Mode.DONE -> fingers.putIfAbsent(t.id, doubleArrayOf(t.x, t.y))
        }
    }

    private fun move(t: Touch.Move, now: Long, out: MutableList<InputEvent>) {
        if (!t.x.isFinite() || !t.y.isFinite()) return
        val last = fingers[t.id] ?: return
        val x = picture.clampX(t.x)
        val y = picture.clampY(t.y)
        val dx = x - last[0]
        val dy = y - last[1]
        last[0] = x
        last[1] = y
        when (mode) {
            Mode.POINTER -> {
                if (t.id != primary) return
                if (!moved && hypot(x - startX, y - startY) > slopPx) moved = true
                pendX += dx * gain
                pendY += dy * gain
            }
            Mode.SCROLL -> {
                if (fingers.keys.indexOf(t.id) > 1) return
                pendX += dx / 2
                pendY += dy / 2
            }
            else -> return
        }
        flush(now, false, out)
    }

    private fun up(id: Int, now: Long, out: MutableList<InputEvent>) {
        if (fingers.remove(id) == null) return
        when (mode) {
            Mode.POINTER -> {
                if (id != primary) return // the finger ignored during a drag
                flush(now, true, out)
                if (buttonHeld) {
                    buttonHeld = false
                    out.add(InputEvent.Button(InputLimits.BTN_LEFT, false))
                } else if (!moved && now - downAt < longPressMs) {
                    out.add(InputEvent.Button(InputLimits.BTN_LEFT, true))
                    out.add(InputEvent.Button(InputLimits.BTN_LEFT, false))
                }
                mode = if (fingers.isEmpty()) Mode.NONE else Mode.DONE
            }
            Mode.SCROLL -> {
                flush(now, true, out)
                mode = if (fingers.isEmpty()) Mode.NONE else Mode.DONE
            }
            Mode.DONE -> if (fingers.isEmpty()) mode = Mode.NONE
            Mode.NONE -> {}
        }
    }

    private fun flush(now: Long, force: Boolean, out: MutableList<InputEvent>) {
        if (pendX == 0.0 && pendY == 0.0) return
        if (!force && lastFlush != Long.MIN_VALUE && now - lastFlush < sampleMs) return
        lastFlush = now
        val (dx, dy) = pendX to pendY
        pendX = 0.0
        pendY = 0.0
        out.add(
            if (mode == Mode.SCROLL) {
                InputEvent.Scroll(clamp(dx, InputLimits.MAX_SCROLL_PER_EVENT), clamp(dy, InputLimits.MAX_SCROLL_PER_EVENT))
            } else {
                InputEvent.PointerMotion(clamp(dx, InputLimits.MAX_MOTION_PER_EVENT), clamp(dy, InputLimits.MAX_MOTION_PER_EVENT))
            },
        )
    }

    override fun toString(): String = "TouchTrackpad { .. }"

    private companion object {
        fun clamp(v: Double, max: Double) = v.coerceIn(-max, max)
    }
}
