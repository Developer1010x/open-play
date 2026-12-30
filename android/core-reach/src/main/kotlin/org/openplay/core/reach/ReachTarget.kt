package org.openplay.core.reach

import java.util.concurrent.atomic.AtomicBoolean

/**
 * A receiver on another network, for the sender. A port of `ReachTarget` in
 * `crates/apps/openplay-sender/src/casting/openplay/reach.rs`.
 *
 * The rules of Reach, which the app built on this must keep:
 *
 * - Only [typed] makes one, so an unpinned connection through a relay always
 *   starts with somebody typing an ID. Nothing from the network makes one.
 * - The receiver is **unpinned**: there is no fingerprint to pin, and the relay is
 *   not trusted. So the code exchange runs every time, bound to the certificate
 *   seen inside the pipe; Allow is asked every time on the receiver.
 * - **Nothing is remembered** and nothing remembered is used: the `SessionRequest`
 *   says `paired: false`, and no secret is saved after the code.
 * - **No reconnect**: an ID works once. [connect] can be called once; a second
 *   call throws [ReachError.USED] without touching the network.
 * - The relay carries signaling only, never video.
 */
class ReachTarget private constructor(
    val relay: RelayAddress,
    private val id: ReachId,
    /** The STUN server the user typed, as libwebrtc takes it, or null: then none is contacted. */
    val stun: String?,
) {
    private val used = AtomicBoolean(false)

    /** Connects through the relay with the typed ID. Once. */
    fun connect(client: ReachClient = ReachClient(relay)): RelayPipe {
        require(client.relay == relay) { "the client is for another relay" }
        if (!used.compareAndSet(false, true)) throw ReachException(ReachError.USED)
        return client.connect(id)
    }

    override fun toString(): String = "ReachTarget(<hidden>)"

    companion object {
        /** Rust's text when the relay field is empty. */
        const val NO_RELAY = "Type the address of the relay"

        /**
         * Checks what the user typed, before anything goes over the network. The
         * [IllegalArgumentException]'s message is for the user.
         */
        fun typed(relay: String, id: String, stun: String = ""): ReachTarget {
            if (relay.trim { ReachId.isRustWhitespace(it) }.isEmpty()) throw IllegalArgumentException(NO_RELAY)
            val address = try {
                RelayAddress.parse(relay)
            } catch (e: ReachException) {
                throw IllegalArgumentException(e.message, e)
            }
            val typedId = ReachId.of(id)
            return ReachTarget(address, typedId, StunServer.parse(stun))
        }
    }
}
