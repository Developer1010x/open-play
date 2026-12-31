package org.openplay.core.reach

import java.io.IOException

/** What can go wrong at the relay: `ReachError` in `client.rs`, with the same texts for the user. */
enum class ReachError(private val text: String) {
    BAD_ADDRESS("Not a relay address: %s"),
    UNREACHABLE("Could not reach the relay at %s"),
    TIMEOUT("The relay did not answer in time"),

    /** Wrong, used or expired ID. The relay does not say which. */
    UNKNOWN_ID("The relay knows no such ID. It may be used or expired, ask for a new one"),
    BUSY("The relay takes no more connections right now. Try again in a few minutes"),

    /** Nobody used the ID in time. Park again to get a new one. */
    EXPIRED("The ID has expired"),
    CLOSED("The relay closed the connection"),
    PROTOCOL("The relay sent something unexpected"),

    /** Not in Rust's enum: the sender's `ID_IS_USED`, for a second use of one typed ID. */
    USED("A Reach ID works only once. To cast again, ask for a new one"),
    ;

    internal fun message(detail: String?): String = if (text.contains("%s")) text.format(detail.orEmpty()) else text

    companion object {
        fun of(refusal: Refusal): ReachError = when (refusal) {
            Refusal.NO -> UNKNOWN_ID
            Refusal.BUSY -> BUSY
            Refusal.EXPIRED -> EXPIRED
        }
    }
}

/**
 * A Reach failure, with a message meant for the user. Never holds an ID, a
 * code or anything that crossed the pipe.
 */
class ReachException(val error: ReachError, detail: String? = null, cause: Throwable? = null) :
    IOException(error.message(detail), cause)
