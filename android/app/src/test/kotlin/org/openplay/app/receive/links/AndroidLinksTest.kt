package org.openplay.app.receive.links

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/** What the files question says about where files go, per Android version. */
class AndroidLinksTest {
    @Test
    fun `Android 10 and later say Downloads`() {
        assertEquals("Downloads/OpenPlay", AndroidLinks.savedIn(29, "org.openplay"))
        assertEquals(
            "Each transfer still asks you first. Files go to Downloads/OpenPlay and are never opened.",
            AndroidLinks.filesQuestion(AndroidLinks.savedIn(36, "org.openplay")),
        )
    }

    @Test
    fun `before Android 10 the app's own folder is named, never Downloads`() {
        for (sdk in 26..28) {
            assertEquals("this app's folder (Android/data/org.openplay/files/Download)", AndroidLinks.savedIn(sdk, "org.openplay"))
        }
        assertEquals("this app's private storage", AndroidLinks.savedIn(27, "org.openplay", shared = false))
    }
}
