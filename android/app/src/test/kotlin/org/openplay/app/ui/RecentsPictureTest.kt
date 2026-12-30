package org.openplay.app.ui

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/** One owner of the recents picture: off while any reason holds it, on again only when none does. */
class RecentsPictureTest {
    private val set = ArrayList<Boolean>()
    private val picture = RecentsPicture { set += it }

    @Test
    fun `it is off while anything holds it and on again after the last lets go`() {
        picture.hold(RecentsPicture.Reason.LINK_BOX, false)
        assertEquals(emptyList<Boolean>(), set, "nothing changed, nothing set")
        picture.hold(RecentsPicture.Reason.LINK_BOX, true)
        picture.hold(RecentsPicture.Reason.LINK_QUESTION, true)
        picture.hold(RecentsPicture.Reason.LINK_BOX, false)
        assertEquals(listOf(false), set, "the question still holds it")
        picture.hold(RecentsPicture.Reason.LINK_QUESTION, false)
        assertEquals(listOf(false, true), set)
    }

    @Test
    fun `a link that goes does not turn on what captions turned off`() {
        picture.hold(RecentsPicture.Reason.CAPTIONS, true)
        picture.hold(RecentsPicture.Reason.LINK_QUESTION, true)
        picture.hold(RecentsPicture.Reason.LINK_QUESTION, false)
        assertEquals(listOf(false), set)
    }
}
