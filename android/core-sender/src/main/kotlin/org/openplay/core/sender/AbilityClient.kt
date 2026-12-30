package org.openplay.core.sender

import org.openplay.core.links.DataChannel
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.SignalingMessage

/**
 * The phone's side of the v3 `ability` exchange during a share, for the
 * abilities it asks the computer for (`input`, `camera`, `notices`, and `link`
 * through [PickUpShare]; docs/architecture.md, "Ability data channels"):
 *
 * - [ask] sends `request`. Nothing opens until the computer answers `grant`;
 *   there is no timeout that turns waiting into a yes.
 * - A `grant` for a kind that was asked opens that kind's data channel (the
 *   asker opens it, after the grant). A `grant` that was not asked for opens
 *   nothing.
 * - A `deny` while asking, or while the channel is open, ends the ability.
 * - The computer's `stop` ends it: the listener is told first (so the driver
 *   can send its last releases on the still-open channel), then the channel is
 *   closed.
 * - [stop] is the phone's own Stop: it sends `stop` and closes the channel.
 * - [channelClosed]: the channel broke or the peer closed it; the computer is
 *   told `stop`, so its grant does not outlive the channel.
 * - [end]: the share is over. Every channel closes, nothing more is sent, and
 *   [ask] is refused from then on.
 * - A `request` from the computer is answered `deny` / `unsupported`: the phone
 *   offers no ability to the computer here.
 *
 * Only a share whose receiver said it carries data channels can ask at all.
 *
 * Call everything from one thread. Nothing here logs, and nothing holds data
 * from a channel.
 */
class AbilityClient(
    /** The receiver's `data_channels` in `SessionAccept`. */
    private val dataChannels: Boolean,
    /** The kinds this phone may ask for. */
    kinds: Set<String>,
    /** Sends on the share's signaling connection; false if it is gone. */
    private val send: (SignalingMessage) -> Boolean,
    /** Opens the data channel labelled with the kind; null if it could not. */
    private val open: (String) -> DataChannel?,
    private val listener: Listener,
    /** Closes [kind]'s channel after the computer's stop; Pick Up leaves the computer time to close it first. */
    private val closeAfterComputer: (String, DataChannel) -> Unit = { _, channel -> channel.close() },
) {
    /** Told when an ability opens, is denied or ends. */
    interface Listener {
        /** The computer granted [kind] and its channel is open (or opening). */
        fun onOpen(kind: String, channel: DataChannel)

        /** The computer said no to a request. */
        fun onDenied(kind: String, reason: AbilityDenyReason)

        /**
         * A granted or asked [kind] ended. [byComputer]: its `stop` or `deny`.
         * Called before the channel is closed.
         */
        fun onEnded(kind: String, byComputer: Boolean)
    }

    /** Where one kind stands: not asked, asked and waiting, or open. */
    enum class State { IDLE, ASKED, OPEN }

    /** What [ask] did. */
    enum class AskResult {
        SENT,

        /** Already asked or open: one at a time per kind, never replaced. */
        ALREADY,

        /** The receiver cannot carry data channels. */
        NO_DATA_CHANNELS,

        /** Not a kind this phone asks for. */
        UNKNOWN_KIND,

        /** The share is over, or the request could not be sent. */
        ENDED,
    }

    private val states = kinds.associateWithTo(LinkedHashMap()) { State.IDLE }
    private val channels = HashMap<String, DataChannel>()
    private var ended = false

    /** Where [kind] stands. A kind this phone does not ask for reads as idle. */
    fun state(kind: String): State = states[kind] ?: State.IDLE

    /**
     * Asks the computer for [kind]. `request` is sent only when the kind is idle, the share is live and the
     * receiver carries data channels.
     */
    fun ask(kind: String): AskResult {
        if (ended) return AskResult.ENDED
        val state = states[kind] ?: return AskResult.UNKNOWN_KIND
        if (!dataChannels) return AskResult.NO_DATA_CHANNELS
        if (state != State.IDLE) return AskResult.ALREADY
        if (!send(SignalingMessage.Ability(AbilityMessage(kind, AbilityAction.Request)))) return AskResult.ENDED
        states[kind] = State.ASKED
        return AskResult.SENT
    }

    /** An `ability` message from the computer. */
    fun onMessage(message: AbilityMessage) {
        if (ended) return
        val kind = message.kind
        val state = states[kind]
        if (state == null) {
            message.unsupportedReply()?.let { tell(it) }
            return
        }
        when (val action = message.action) {
            AbilityAction.Request -> message.unsupportedReply()?.let { tell(it) }
            AbilityAction.Grant -> if (state == State.ASKED) opened(kind)
            is AbilityAction.Deny -> when (state) {
                State.ASKED -> {
                    states[kind] = State.IDLE
                    listener.onDenied(kind, action.reason)
                }
                State.OPEN -> finish(kind, byComputer = true, tell = false)
                State.IDLE -> {}
            }
            AbilityAction.Stop -> if (state != State.IDLE) finish(kind, byComputer = true, tell = false)
            AbilityAction.Unknown -> {}
        }
    }

    /** Stop pressed on the phone (or its page left). */
    fun stop(kind: String) {
        if (ended || state(kind) == State.IDLE) return
        finish(kind, byComputer = false, tell = true)
    }

    /** [channel] of [kind] closed under us. Ignored if it is not the open one. */
    fun channelClosed(kind: String, channel: DataChannel) {
        if (ended || state(kind) != State.OPEN || channels[kind] !== channel) return
        finish(kind, byComputer = false, tell = true)
    }

    /** The share is over: every channel closes and nothing more is sent. */
    fun end() {
        if (ended) return
        ended = true
        for ((kind, state) in states.entries.toList()) {
            if (state == State.IDLE) continue
            states[kind] = State.IDLE
            listener.onEnded(kind, byComputer = false)
            channels.remove(kind)?.close()
        }
    }

    private fun opened(kind: String) {
        val channel = open(kind)
        if (channel == null) {
            // Could not open: give the grant back rather than hold it unused.
            states[kind] = State.IDLE
            tell(SignalingMessage.Ability(AbilityMessage(kind, AbilityAction.Stop)))
            listener.onEnded(kind, byComputer = false)
            return
        }
        states[kind] = State.OPEN
        channels[kind] = channel
        listener.onOpen(kind, channel)
    }

    private fun finish(kind: String, byComputer: Boolean, tell: Boolean) {
        states[kind] = State.IDLE
        if (tell) tell(SignalingMessage.Ability(AbilityMessage(kind, AbilityAction.Stop)))
        listener.onEnded(kind, byComputer)
        val channel = channels.remove(kind) ?: return
        if (byComputer) closeAfterComputer(kind, channel) else channel.close()
    }

    /** Best effort: a connection that is gone ends the share anyway. */
    private fun tell(message: SignalingMessage) {
        val _ = send(message)
    }

    override fun toString(): String = "AbilityClient(ended=$ended, states=$states)"
}
