package org.openplay.app.ui

/**
 * The one owner, per page, of whether Android may keep a picture of it for the
 * recents list (`setRecentsScreenshotEnabled`, Android 13 and newer). The
 * system stores that picture, so it is off while anything on the page must not
 * be stored. It is off while any [Reason] holds it, so that one feature letting
 * go never turns it on under another. UI thread only.
 */
class RecentsPicture(private val set: (Boolean) -> Unit) {
    enum class Reason {
        /** Captions were turned on; they never let go. */
        CAPTIONS,

        /** A link waits for Open or Dismiss. */
        LINK_QUESTION,

        /** A "Send link" box holds text. */
        LINK_BOX,
    }

    private val held = HashSet<Reason>()

    /** [reason] holds the picture off, or lets go. */
    fun hold(reason: Reason, on: Boolean) {
        val was = held.isEmpty()
        if (on) held.add(reason) else held.remove(reason)
        if (held.isEmpty() != was) set(held.isEmpty())
    }

    companion object {
        /** The owner for [activity]'s page; does nothing before Android 13. */
        fun of(activity: android.app.Activity) = RecentsPicture { on ->
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) activity.setRecentsScreenshotEnabled(on)
        }
    }
}
