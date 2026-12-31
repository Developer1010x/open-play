package org.openplay.app.receive.links

import org.openplay.core.abilities.Ability
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.links.pickup.linkForDisplay
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.abilities.PromptId as AbilityPromptId

/**
 * What the screen shows of Quick Send, Shared Clipboard and Pick Up. At most one
 * question at a time is drawn, and never while the gate's Allow or code page is
 * up: the screen picks, in this order, the gate, [question], an offered
 * [transfer], then [link]. Nothing here holds clipboard text, and `toString`
 * prints no file name or link.
 */
data class LinksView(
    /** "<device> wants to send you files / share your clipboard / open links here". */
    val question: AbilityQuestion? = null,
    /** The transfer offered, running, or just over. */
    val transfer: TransferView? = null,
    /** A link waiting for Open or Dismiss. */
    val link: LinkView? = null,
    /** What each sender is allowed now, for the Stop buttons. */
    val grants: List<GrantView> = emptyList(),
    /** The last thing worth telling the person, in one sentence. */
    val note: String? = null,
) {
    /** Whether a question for the person is waiting (the cast steps aside for it). */
    val asks: Boolean get() = question != null || link != null || transfer?.stage is TransferStage.Offered
}

/** The ability question on screen: which sender asks, for which ability, and the sentence shown. */
data class AbilityQuestion(
    val connection: ConnectionId,
    val prompt: AbilityPromptId,
    val ability: Ability,
    /** core-abilities' sentence: "<name> wants to send you files". The name is the sender's, sanitised by the gate. */
    val text: String,
    /** The sender came through a relay: the question says the cast is over the internet. */
    val viaRelay: Boolean,
)

/** One ability one sender is allowed now, for its Stop button. */
data class GrantView(
    val connection: ConnectionId,
    val sender: String,
    val ability: Ability,
    /** For the clipboard and links: the channel is open, so something can cross. */
    val connected: Boolean,
    /** As [AbilityQuestion.viaRelay]. */
    val viaRelay: Boolean,
)

/** The Quick Send transfer on screen: its sender and the stage it is at. */
data class TransferView(val connection: ConnectionId, val sender: String, val stage: TransferStage, val viaRelay: Boolean)

/** Where a Quick Send transfer is: offered, receiving, saving, saved, or ended without every file. */
sealed interface TransferStage {
    /** Waiting for Accept or Decline. [names] are the first few paths as they will be saved, already sanitised. */
    class Offered(val offer: Long, val text: String, val names: List<Pair<String, ULong>>, val count: Int, val total: ULong) :
        TransferStage {
        override fun toString() = "Offered"
    }

    /** Accepted and arriving: bytes written so far, out of the total. */
    data class Receiving(val written: ULong, val total: ULong) : TransferStage

    /** Verified; being copied to where the person finds it. */
    data object Saving : TransferStage

    /** Copied out: how many files, and the place named to the person. */
    data class Saved(val count: Int, val where: String) : TransferStage

    /** Over without every file, with a sentence for the person. */
    data class Ended(val text: String) : TransferStage
}

/** A Pick Up link waiting for Open or Dismiss. `toString` prints none of it. */
class LinkView(
    val connection: ConnectionId,
    val id: LinkPromptId,
    /** "<name> (name chosen by the sender) wants to open <host>". */
    val text: String,
    /** The sender's name, which it chose itself. */
    val sender: String,
    /** The full host, with the port when the link names one: shown on a line of its own. */
    val host: String,
    /** The full normalised link: what Open opens. */
    val url: String,
    val lookAlike: Boolean,
    val localNetwork: Boolean,
    /** As [AbilityQuestion.viaRelay]. */
    val viaRelay: Boolean,
) {
    /** [url] as the question draws it, cut in the middle when long. */
    val shownUrl: String get() = linkForDisplay(url)

    override fun toString() = "LinkView { .. }"
}
