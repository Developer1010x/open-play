package org.openplay.core.input

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.InputEvent

/**
 * [TouchControl] with [TouchTrackpad]: the trackpad gestures, the release-everything rules (Stop, revoke, a
 * dropped link), the keyboard field, and that nothing prints an event or a position.
 */
class TouchControlTest {
    private val left = InputLimits.BTN_LEFT
    private val press = InputEvent.Button(left, true)
    private val lift = InputEvent.Button(left, false)
    private val rect = ContentRect(0.0, 100.0, 1000.0, 500.0)

    private class Rig(rect: ContentRect) {
        val sent = mutableListOf<InputEvent>()
        val control = TouchControl({ sent += it.event }, rect)

        fun go(now: Long = 0) {
            assertEquals(null, control.arm(AuthenticatedGranted.of(Ability.INPUT, true)!!))
            assertEquals(null, control.start(now))
        }

        fun take(): List<InputEvent> = sent.toList().also { sent.clear() }
    }

    private fun rig() = Rig(rect).also { it.go() }

    /** Down, then hold still past the long press: the left button is held. */
    private fun Rig.hold(now: Long = 0) {
        control.onTouch(Touch.Down(1, 500.0, 300.0), now)
        control.tick(now + 600)
        assertEquals(listOf(press), take())
    }

    // ── Trackpad gestures ─────────────────────────────────────────────────────

    @Test
    fun `a tap is a left click`() {
        val r = rig()
        r.control.onTouch(Touch.Down(1, 500.0, 300.0), 0)
        r.control.onTouch(Touch.Move(1, 505.0, 302.0), 50)
        r.control.onTouch(Touch.Up(1), 120)
        val got = r.take()
        assertEquals(listOf(press, lift), got.filterIsInstance<InputEvent.Button>())
    }

    @Test
    fun `a drag moves the pointer, merged to one event per sample and clamped`() {
        val r = rig()
        r.control.onTouch(Touch.Down(1, 100.0, 300.0), 0)
        r.control.onTouch(Touch.Move(1, 110.0, 300.0), 20)
        r.control.onTouch(Touch.Move(1, 120.0, 305.0), 25) // within 17 ms: merged
        r.control.onTouch(Touch.Move(1, 130.0, 305.0), 30) // still merged
        r.control.tick(40)
        r.control.onTouch(Touch.Move(1, 990.0, 305.0), 60) // a huge jump is cut to 500
        r.control.onTouch(Touch.Up(1), 70)
        assertEquals(
            listOf(
                InputEvent.PointerMotion(10.0, 0.0),
                InputEvent.PointerMotion(20.0, 5.0),
                InputEvent.PointerMotion(InputLimits.MAX_MOTION_PER_EVENT, 0.0),
            ),
            r.take(),
        )
    }

    @Test
    fun `a long press drags and lifting releases`() {
        val r = rig()
        r.hold()
        r.control.onTouch(Touch.Move(1, 600.0, 300.0), 700)
        r.control.onTouch(Touch.Up(1), 800)
        assertEquals(listOf(InputEvent.PointerMotion(100.0, 0.0), lift), r.take())
    }

    @Test
    fun `two fingers scroll and click nothing`() {
        val r = rig()
        r.control.onTouch(Touch.Down(1, 400.0, 300.0), 0)
        r.control.onTouch(Touch.Down(2, 600.0, 300.0), 10)
        r.control.onTouch(Touch.Move(1, 400.0, 340.0), 30)
        r.control.onTouch(Touch.Move(2, 600.0, 340.0), 31)
        r.control.onTouch(Touch.Down(3, 500.0, 200.0), 32) // a third finger is ignored
        r.control.onTouch(Touch.Move(3, 500.0, 500.0), 33)
        r.control.onTouch(Touch.Up(2), 60)
        r.control.onTouch(Touch.Up(1), 70)
        r.control.onTouch(Touch.Up(3), 80)
        assertEquals(listOf(InputEvent.Scroll(0.0, 20.0), InputEvent.Scroll(0.0, 20.0)), r.take())
    }

    @Test
    fun `a touch on the letterbox bars is ignored, a drag out is held at the edge`() {
        val r = rig()
        r.control.onTouch(Touch.Down(1, 500.0, 50.0), 0)
        r.control.onTouch(Touch.Move(1, 500.0, 300.0), 30)
        r.control.onTouch(Touch.Up(1), 60)
        assertEquals(emptyList<InputEvent>(), r.take())

        r.control.onTouch(Touch.Down(1, 500.0, 550.0), 100)
        r.control.onTouch(Touch.Move(1, 500.0, 900.0), 130)
        r.control.onTouch(Touch.Up(1), 160)
        assertEquals(listOf(InputEvent.PointerMotion(0.0, 50.0)), r.take())
    }

    @Test
    fun `letterbox fits the frame and centres it`() {
        val r = ContentRect.letterbox(1000.0, 1000.0, 1920.0, 1080.0)
        assertEquals(0.0, r.left, 1e-9)
        assertEquals(1000.0, r.width, 1e-9)
        assertEquals(562.5, r.height, 1e-9)
        assertEquals(218.75, r.top, 1e-9)
    }

    @Test
    fun `a layout change cancels the gesture with a release`() {
        val r = rig()
        r.hold()
        r.control.layoutChanged(ContentRect(0.0, 0.0, 500.0, 1000.0), 700)
        assertEquals(listOf(lift), r.take())
        r.control.onTouch(Touch.Move(1, 100.0, 100.0), 720)
        r.control.onTouch(Touch.Up(1), 740)
        assertEquals(emptyList<InputEvent>(), r.take(), "the old gesture is not remapped")
    }

    // ── Release-everything rules ──────────────────────────────────────────────

    @Test
    fun `nothing is sent before a grant and a start`() {
        val r = Rig(rect)
        r.control.onTouch(Touch.Down(1, 500.0, 300.0), 0)
        r.control.onTouch(Touch.Up(1), 10)
        r.control.arm(AuthenticatedGranted.of(Ability.INPUT, true)!!)
        r.control.onTouch(Touch.Down(1, 500.0, 300.0), 20)
        r.control.onTouch(Touch.Up(1), 30)
        assertEquals(emptyList<InputEvent>(), r.take())
    }

    @Test
    fun `stop sends the release of a held touch`() {
        val r = rig()
        r.hold()
        r.control.stop()
        assertEquals(listOf(lift), r.take())
        assertEquals(SenderState.RELEASED, r.control.state)
        r.control.onTouch(Touch.Move(1, 600.0, 300.0), 700)
        r.control.onTouch(Touch.Up(1), 800)
        r.control.stop()
        assertEquals(emptyList<InputEvent>(), r.take())
    }

    @Test
    fun `revoke sends the release of a held touch`() {
        val r = rig()
        r.hold()
        r.control.revoked()
        assertEquals(listOf(lift), r.take())
        assertEquals(SenderState.RELEASED, r.control.state)
    }

    @Test
    fun `a held touch is released when the link drops, and nothing is sent`() {
        val r = rig()
        r.hold()
        assertEquals(1, r.control.channelLost())
        assertEquals(SenderState.RELEASED, r.control.state)
        // The finger is still down and moves and lifts: nothing goes out.
        r.control.onTouch(Touch.Move(1, 600.0, 300.0), 700)
        r.control.tick(5_000)
        r.control.onTouch(Touch.Up(1), 800)
        assertEquals(emptyList<InputEvent>(), r.take())
        // A new grant starts clean: the old hold is not carried over.
        r.go(900)
        r.control.onTouch(Touch.Down(2, 500.0, 300.0), 1_000)
        r.control.onTouch(Touch.Up(2), 1_050)
        r.control.stop()
        assertEquals(listOf(press, lift), r.take())
    }

    @Test
    fun `a button held with nothing sent is released as the host's watchdog does`() {
        val r = rig()
        r.hold(0)
        r.control.tick(600 + InputLimits.WATCHDOG_RELEASE_MS - 1)
        assertEquals(emptyList<InputEvent>(), r.take())
        r.control.tick(600 + InputLimits.WATCHDOG_RELEASE_MS)
        assertEquals(listOf(lift), r.take())
        // The drag is over; the finger still down does nothing until lifted.
        r.control.onTouch(Touch.Move(1, 700.0, 300.0), 3_000)
        r.control.onTouch(Touch.Up(1), 3_100)
        r.control.tick(9_000)
        assertEquals(emptyList<InputEvent>(), r.take())
        assertEquals(SenderState.CAPTURING, r.control.state)
    }

    @Test
    fun `motion during a drag keeps the button held`() {
        val r = rig()
        r.hold(0)
        var now = 600L
        repeat(10) {
            now += 500
            r.control.onTouch(Touch.Move(1, 500.0 + it, 300.0), now)
            r.control.tick(now)
        }
        assertTrue(r.take().none { it == lift })
    }

    @Test
    fun `a tap storm stays under the host's button budget and sends no unmatched release`() {
        val r = rig()
        var now = 0L
        repeat(500) {
            r.control.onTouch(Touch.Down(1, 500.0, 300.0), now)
            r.control.onTouch(Touch.Up(1), now)
            now += 2 // 500 taps a second
        }
        val got = r.take()
        // Any host window of WINDOW_MS overlaps at most two of the phone's.
        val perHostWindow = got.size
        assertTrue(perHostWindow <= InputLimits.BUTTON_BUDGET, "sent $perHostWindow button events in 1 s")
        var down = false
        for (e in got) {
            e as InputEvent.Button
            assertTrue(e.pressed != down, "press and release must alternate")
            down = e.pressed
        }
        assertEquals(false, down)
    }

    // ── The keyboard field ────────────────────────────────────────────────────

    @Test
    fun `a typed key goes as press and release only while capturing`() {
        val idle = Rig(rect)
        idle.control.onKey(30, true, 0)
        idle.control.onKey(30, false, 1)
        assertTrue(idle.take().isEmpty())

        val r = rig()
        r.control.onKey(30, true, 10)
        r.control.onKey(30, false, 11)
        assertEquals(listOf(InputEvent.Key(30, true), InputEvent.Key(30, false)), r.take())

        // A release of a key that was never sent as down is not sent.
        r.control.onKey(31, false, 12)
        assertTrue(r.take().isEmpty())

        // Stop releases a key still down; afterwards nothing goes.
        r.control.onKey(42, true, 13)
        r.take()
        r.control.stop()
        assertEquals(listOf(InputEvent.Key(42, false)), r.take())
        r.control.onKey(30, true, 14)
        assertTrue(r.take().isEmpty())
    }

    @Test
    fun `typed keys stay under the phone's half of the host's key budget`() {
        val r = rig()
        repeat(InputLimits.KEY_BUDGET) { i ->
            r.control.onKey(30, true, 100L + i)
            r.control.onKey(30, false, 100L + i)
        }
        val keys = r.take()
        assertEquals(InputLimits.KEY_BUDGET / 2, keys.size)
        assertEquals(keys.count { (it as InputEvent.Key).pressed }, keys.count { !(it as InputEvent.Key).pressed })
    }

    @Test
    fun `nothing prints an event or a position`() {
        assertEquals("TouchControl { .. }", rig().control.toString())
        assertEquals("TouchTrackpad { .. }", TouchTrackpad(rect).toString())
    }
}
