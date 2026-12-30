package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/** The switch: off for every new cast, the sound tapped only while on, everything let go when it goes off. */
class CastCaptionsTest {
    private class Backend(val refuse: Boolean = false) : SpeechBackend {
        var captions: LiveCaptions? = null
        var stops = 0
        override fun start(captions: LiveCaptions) {
            this.captions = captions
            if (refuse) captions.onRecognizerGone(problem = true, why = Notice.NO_LANGUAGE)
        }
        override fun stop() { stops++ }
    }

    private var refuse = false
    private val backends = mutableListOf<Backend>()
    private val tapped = mutableMapOf<Long, LiveCaptions>()
    private val views = mutableListOf<CaptionsView>()
    private val switch = CastCaptions(
        audio = { cast, to -> if (to == null) tapped.remove(cast) else tapped[cast] = to },
        backend = { Backend(refuse).also { backends += it } },
        changed = { views += it },
    )

    @Test
    fun `off until asked, and there is nothing to ask for without a cast`() {
        switch.toggle(null)
        switch.follow(1)
        assertEquals(CaptionsView(), switch.view)
        assertEquals(0, backends.size)
        assertEquals(0, tapped.size)
    }

    @Test
    fun `on taps the sound of this cast, off lets go of everything`() {
        switch.follow(1)
        switch.toggle(null)
        assertEquals(Phase.STARTING, switch.view.phase)
        assertEquals(setOf(1L), tapped.keys)
        backends[0].captions!!.onText("SECRETMARKER", final = false)
        assertEquals(CaptionsView.HEADER_ON, switch.view.header)
        assertEquals(listOf("SECRETMARKER"), switch.view.lines)
        assertFalse(switch.view.toString().contains("SECRET"))

        switch.toggle(null)
        assertEquals(CaptionsView(), switch.view)
        assertNull(switch.view.header)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[0].stops)
        assertNull(backends[0].captions!!.nextPcm(10, 0))
    }

    @Test
    fun `another cast, or none, starts off`() {
        switch.follow(1)
        switch.toggle(null)
        switch.follow(1)
        assertEquals(Phase.STARTING, switch.view.phase)
        switch.follow(2)
        assertEquals(Phase.OFF, switch.view.phase)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[0].stops)
        switch.toggle(null)
        switch.follow(null)
        assertEquals(Phase.OFF, switch.view.phase)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[1].stops)
    }

    @Test
    fun `hidden behind a question they pause, and come back with the picture`() {
        switch.follow(1)
        switch.toggle(null)
        backends[0].captions!!.onText("before", final = true)
        switch.follow(null)
        assertEquals(CaptionsView(), switch.view)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[0].stops)
        switch.follow(null)
        switch.follow(1)
        assertEquals(Phase.STARTING, switch.view.phase)
        assertEquals(setOf(1L), tapped.keys)
        assertEquals(2, backends.size)
        assertEquals(emptyList<String>(), switch.view.lines)
    }

    @Test
    fun `no coming back for another cast, after leaving, after off, or once unavailable`() {
        switch.follow(1)
        switch.toggle(null)
        switch.follow(null)
        switch.follow(2)
        switch.follow(1)
        assertEquals(Phase.OFF, switch.view.phase)

        switch.toggle(null)
        switch.leave()
        switch.follow(1)
        assertEquals(Phase.OFF, switch.view.phase)

        switch.toggle(null)
        switch.follow(null)
        switch.leave()
        switch.follow(1)
        assertEquals(Phase.OFF, switch.view.phase)

        switch.toggle(null)
        switch.toggle(null)
        switch.follow(null)
        switch.follow(1)
        assertEquals(Phase.OFF, switch.view.phase)

        switch.toggle(null)
        switch.follow(null)
        switch.follow(1) { Notice.MICROPHONE_ALLOWED }
        assertEquals(CaptionsView(notice = Notice.MICROPHONE_ALLOWED), switch.view)
        assertEquals(0, tapped.size)
    }

    @Test
    fun `the microphone permission given while on turns them off at the next tick`() {
        switch.follow(1)
        switch.toggle(null)
        switch.tick(microphoneAllowed = false)
        assertEquals(Phase.STARTING, switch.view.phase)
        switch.tick(microphoneAllowed = true)
        assertEquals(CaptionsView(notice = Notice.MICROPHONE_ALLOWED), switch.view)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[0].stops)
        // Not a pause: they do not come back by themselves.
        switch.follow(null)
        switch.follow(1)
        assertEquals(Phase.OFF, switch.view.phase)
    }

    @Test
    fun `the header says who makes the captions and claims nothing about the network`() {
        val header = CaptionsView.HEADER_ON
        assertTrue("automatic captions" in header && "may be wrong" in header, header)
        assertTrue("by this device's speech recognition" in header, header)
        assertFalse("offline" in header.lowercase() || "on-device" in header.lowercase(), header)
    }

    @Test
    fun `words from a recogniser already let go are not shown`() {
        switch.follow(1)
        switch.toggle(null)
        val old = backends[0].captions!!
        switch.off()
        switch.toggle(null)
        old.onText("late", final = true)
        assertEquals(emptyList<String>(), switch.view.lines)
    }

    @Test
    fun `an unavailable device makes a notice, no tap and no recogniser start`() {
        switch.follow(1)
        switch.toggle(Notice.NEEDS_NEWER_ANDROID)
        assertEquals(CaptionsView(notice = Notice.NEEDS_NEWER_ANDROID), switch.view)
        assertNull(backends[0].captions)
        assertEquals(0, tapped.size)
    }

    @Test
    fun `a recogniser that dies, at once or later, takes only the captions with it`() {
        switch.follow(1)
        switch.toggle(null)
        backends[0].captions!!.onRecognizerGone(problem = true)
        assertEquals(CaptionsView(notice = Notice.RECOGNITION_PROBLEM), switch.view)
        assertEquals(0, tapped.size)
        assertEquals(1, backends[0].stops)

        refuse = true
        switch.toggle(null)
        assertEquals(CaptionsView(notice = Notice.NO_LANGUAGE), switch.view)
        assertEquals(0, tapped.size)
    }
}
