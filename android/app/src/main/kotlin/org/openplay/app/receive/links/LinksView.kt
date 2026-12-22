package org.openplay.app.receive.links

import org.openplay.core.abilities.Ability
import org.openplay.core.links.pickup.LinkPromptId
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

data class AbilityQuestion(
    val connection: ConnectionId,
    val prompt: AbilityPromptId,
    val ability: Ability,
    /** core-abilities' sentence: "<name> wants to send you files". The name is the sender's, sanitised by the gate. */
    val text: String,
)

data class GrantView(
    val connection: ConnectionId,
    val sender: String,
    val ability: Ability,
    /** For the clipboard: its channel is open, so text can cross. */
    val connected: Boolean,
)

data class TransferView(val connection: ConnectionId, val sender: String, val stage: TransferStage)

sealed interface TransferStage {
    /** Waiting for Accept or Decline. [names] are the first few paths as they will be saved, already sanitised. */
    class Offered(val offer: Long, val text: String, val names: List<Pair<String, ULong>>, val count: Int, val total: ULong) :
        TransferStage {
        override fun toString() = "Offered"
    }

    data class Receiving(val written: ULong, val total: ULong) : TransferStage

    /** Verified; being copied to where the person finds it. */
    data object Saving : TransferStage

    data class Saved(val count: Int, val where: String) : TransferStage

    /** Over without every file, with a sentence for the person. */
    data class Ended(val text: String) : TransferStage
}

class LinkView(
    val connection: ConnectionId,
    val id: LinkPromptId,
    /** "<name> (name chosen by the sender) wants to open <host>". */
    val text: String,
    /** The full normalised link: what Open opens. */
    val url: String,
    val lookAlike: Boolean,
    val localNetwork: Boolean,
) {
    override fun toString() = "LinkView { .. }"
}
