package org.openplay.core.reach

/**
 * What the screens say about Reach, word for word what the desktop says
 * (`window/reach.rs`, `net/reach.rs`, `app/reach_dialog.rs` and
 * `casting/openplay/reach.rs`; `ReachWordingTest` reads them out of the Rust).
 */
object ReachWording {
    const val RECEIVER_SWITCH = "Reach (EXPERIMENTAL): receive over the internet"

    /** Read before Reach can be turned on, each time. */
    const val RECEIVER_NOTICE =
        "This connects through a relay server you choose. It will see your IP address, when you " +
            "connect and how much data flows, but not what is cast. If you give a STUN server, that " +
            "one will also see your IP address. Anyone with the ID can ask to cast; you still have " +
            "to press Allow, and they need the code. It has not been tried across real networks."

    /** Read before a cast through a relay. */
    const val SENDER_NOTICE =
        "For a screen on another network. This connects through a relay server you choose. It " +
            "will see your IP address, when you connect and how much data flows, but not what you " +
            "cast. If you give a STUN server, that one will also see your IP address. You will need " +
            "the code shown on the receiver, each time. It has not been tried across real networks."

    const val NO_STUN =
        "Without a STUN server the cast connects only if the two computers can already reach each other."

    /** On a question from a sender that came through a relay (window/clipboard.rs). */
    const val VIA_INTERNET = "This cast comes over the internet, through a relay."

    /** The same on the clipboard question, the desktop's two sentences whole. */
    const val CLIPBOARD_VIA_INTERNET = "$VIA_INTERNET Text sent in either direction crosses the internet."

    const val OFF_NOTE = "Reach is off and its ID no longer works."

    const val OFF_NOTE_CASTING =
        "Reach is off and its ID no longer works. The cast that came through the relay " +
            "carries on till you disconnect it."

    /** The receiver's: the video found no direct way. The relay does not carry it. */
    const val RECEIVER_NO_DIRECT =
        "Could not connect directly to the other computer, and the relay does not carry video. " +
            "Put both computers on the same VPN (such as Tailscale) and cast to this one by its " +
            "VPN address."

    /** The sender's. */
    const val SENDER_NO_DIRECT =
        "Could not connect directly to the receiver, and the relay does not carry video. " +
            "Put both computers on the same VPN (such as Tailscale) and add the receiver by its " +
            "VPN address"

    const val ID_IS_USED = "A Reach ID works only once. To cast again, ask for a new one"

    /** `Ok(Ended)` apart, every end of a cast through a relay says this too: its ID is used up. */
    fun lastWord(reason: String): String =
        if (reason == ID_IS_USED) reason else "${reason.trimEnd('.')}. $ID_IS_USED"

    const val MISTYPED = "This ID has a typing mistake"

    /** How long each side looks for a direct way once the sender is let in. */
    const val RECEIVER_DIRECT_LIMIT_MS = 40_000L
    const val SENDER_DIRECT_LIMIT_MS = 30_000L

    /**
     * Above the ID, or why there is none now, as `show_view` words it. The ID
     * itself is not in these lines. [nowMs] is on [ReachView]'s clock.
     */
    fun status(view: ReachView, nowMs: Long): String {
        fun left(until: Long) = ((until - nowMs) / 1000).coerceAtLeast(0)
        return when (view) {
            ReachView.Off -> ""
            ReachView.Connecting -> "Reach: asking the relay for an ID..."
            is ReachView.Ready -> {
                val s = left(view.untilMs)
                "New ID in ${s / 60}:${(s % 60).toString().padStart(2, '0')}"
            }
            ReachView.Used -> "Reach: the ID was used. A new one comes when that request is answered."
            is ReachView.Pause -> "Reach: ${view.why}. New ID in ${left(view.untilMs)} s"
            ReachView.Full -> "Reach: no ID, because the screen is full."
        }
    }

    const val ID_TITLE = "Reach ID (EXPERIMENTAL), for one person to cast over the internet"

    /** Whether the whole ID is there and cannot be right (`mistyped` in reach_dialog.rs). */
    fun mistyped(id: String): Boolean =
        id.count { !ReachId.isRustWhitespace(it) && it != '-' } >= 11 && ReachId.parse(id) == null
}
