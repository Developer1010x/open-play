package org.openplay.app.receive

/**
 * Where one admitted sender's cast is, as the video page shows it. Pure Kotlin,
 * so the words are unit-tested on a desktop JVM (`CastStatusTest`).
 */
enum class CastPhase {
    /** Let in; the offer, the answer and ICE are crossing, no frame yet. */
    CONNECTING,

    /** Frames are on screen. */
    LIVE,

    /** The media path dropped; libwebrtc may still find it again. */
    INTERRUPTED,
}

/**
 * The words and numbers of a cast's status: the status line of each phase, how long an
 * interrupted cast waits, and the Second Screen size to pick for a screen.
 */
object CastStatus {
    /**
     * Seconds an interrupted cast waits for libwebrtc to find the path again
     * before the receiver ends it. This only ever ends a cast; nothing here lets
     * anyone in.
     */
    const val INTERRUPTED_GRACE_MS = 10_000L

    /**
     * The status line of a live cast. It must never say "ended", "failed",
     * "stopped" or "error" while the cast is live (CLAUDE.md, "Project status");
     * `CastStatusTest` holds every phase to that. [sender] is the sender's
     * sanitised `display_name`.
     */
    fun text(phase: CastPhase, sender: String): String = when (phase) {
        CastPhase.CONNECTING -> "Connecting to $sender…"
        CastPhase.LIVE -> "Casting from $sender"
        CastPhase.INTERRUPTED -> "Connection interrupted, waiting for $sender…"
    }

    /** Second Screen sizes the computer offers (`ScreenSize` in the sender's `app/options.rs`). */
    val SECOND_SCREEN_SIZES: List<Pair<Int, Int>> = listOf(1280 to 720, 1920 to 1080, 2560 to 1440, 3840 to 2160)

    /**
     * The Second Screen size to pick on the computer for a screen of [width] x
     * [height] pixels (#189): the largest offered size that fits inside the
     * screen held in landscape, else the smallest. A virtual monitor that fits
     * fills the tablet edge to edge when the aspect ratios match and is
     * letterboxed, never cropped, when they do not.
     */
    fun secondScreenSize(width: Int, height: Int): Pair<Int, Int> {
        val long = maxOf(width, height)
        val short = minOf(width, height)
        return SECOND_SCREEN_SIZES.lastOrNull { (w, h) -> w <= long && h <= short } ?: SECOND_SCREEN_SIZES.first()
    }
}
