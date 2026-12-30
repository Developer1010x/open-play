package org.openplay.app.receive.links

import java.io.IOException
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.Outcome
import org.openplay.core.abilities.RememberedDevices
import org.openplay.core.abilities.RequestError
import org.openplay.core.abilities.RequestResult
import org.openplay.core.abilities.Scope
import org.openplay.core.abilities.ability
import org.openplay.core.links.DataChannel
import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkClock
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.clipboard.ClipboardChannel
import org.openplay.core.links.clipboard.ClipboardEnded
import org.openplay.core.links.clipboard.ClipboardItem
import org.openplay.core.links.clipboard.ClipboardLink
import org.openplay.core.links.clipboard.ClipboardMode
import org.openplay.core.links.clipboard.Refused
import org.openplay.core.links.clipboard.SourceHints
import org.openplay.core.links.files.FailCode
import org.openplay.core.links.files.FilesReceiveChannel
import org.openplay.core.links.files.QuickSend
import org.openplay.core.links.files.Receiver
import org.openplay.core.links.files.ReceiverEvent
import org.openplay.core.links.pickup.LinkOpener
import org.openplay.core.links.pickup.LinkOutcome
import org.openplay.core.links.pickup.LinkPrompt
import org.openplay.core.links.pickup.LinkPromptId
import org.openplay.core.links.pickup.MAX_LINK_CHARS
import org.openplay.core.links.pickup.OfferError as LinkOfferError
import org.openplay.core.links.pickup.OfferResult as LinkOfferResult
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.abilities.PromptId as AbilityPromptId

/**
 * Quick Send, Shared Clipboard and Pick Up for the senders the gate let in: the
 * receiver side of `crates/apps/openplay-receiver/src/net/files.rs` and
 * `net/clipboard.rs`, over core-abilities' grants and prompt and core-links'
 * drivers. Nothing here lets a sender in; it is reached only for a connection
 * the gate admitted ([admittedChanged]), and [onAbility] comes only from the
 * gate for such a connection.
 *
 * - Each ability needs a person's yes to core-abilities' one prompt, for this
 *   cast only (the wire has no "always", so every grant is session scope). The
 *   prompt never times out. A no stands for the rest of the cast; so does Stop
 *   pressed here; a device that takes its question back three times is not
 *   asked again ([MAX_WITHDRAWN_QUESTIONS]).
 * - A grant is keyed by the connection, never by the id a sender states.
 * - A data channel is kept only while its grant stands ([accepts], read on
 *   libwebrtc's thread), checked again when it opens ([onChannel]), and closed
 *   on Stop, on the sender's stop, and when the session ends.
 * - Quick Send: every transfer is offered to a person (Accept, Decline), never
 *   opened, and written as `.part` files that get their names only once
 *   verified ([ReceivedFiles]). Shared Clipboard is on demand: text leaves only
 *   on a press ([sendClipboard]). Pick Up shows a link and opens it only on Open.
 *
 * Pick Up's channel: Rust has no transport for Pick Up yet (`link.rs` has the
 * check and the prompt only). This build reads a channel labelled `link`, the
 * ability's wire name as protocol 3 says, carrying one link per message as
 * UTF-8 text. That framing is this app's and the `cast_to_android` example's
 * only; the desktop receiver answers `link` with `unsupported`.
 *
 * **Threading.** Every method but [accepts] runs on one thread, the links
 * thread; [post] puts work back on it. No clipboard text, file name, link or
 * message content is logged.
 */
class LinksHub(
    private val reply: (ConnectionId, SignalingMessage) -> Unit,
    private val clock: LinkClock,
    private val files: ReceivedFiles,
    private val platform: Platform,
    /** Runs an action on the links thread later. */
    private val post: (() -> Unit) -> Unit,
    private val onChange: (LinksView) -> Unit,
    private val log: (String) -> Unit = {},
) {
    /** What this hub needs from the device. */
    interface Platform {
        /** Puts text from a sender on this device's clipboard, marked sensitive. Any thread. */
        fun putOnClipboard(text: String)

        /** Opens a checked link (an Intent). Called only after Open was pressed. */
        val opener: LinkOpener
    }

    /** Read by [accepts] on libwebrtc's thread. */
    private class Flags {
        val files = AtomicBoolean(false)
        val clipboard = AtomicBoolean(false)
        val link = AtomicBoolean(false)

        fun of(ability: Ability): AtomicBoolean? = when (ability) {
            Ability.FILES -> files
            Ability.CLIPBOARD -> clipboard
            Ability.LINK -> link
            else -> null
        }
    }

    private class FilesRun(val channel: DataChannel, val receiver: Receiver, val dir: java.nio.file.Path) {
        lateinit var driver: FilesReceiveChannel
        var offer = 0L
        var total = 0uL
        var overSince: Long? = null
        var finished = false
    }

    private class ClipRun(val channel: DataChannel, val driver: ClipboardChannel)

    private class LinkRun(val channel: DataChannel) {
        var refusedInARow = 0
    }

    private class Peer(val connection: ConnectionId, var name: String, val viaRelay: Boolean) {
        val key: String = connection.toString()
        val denied = HashSet<Ability>()
        val withdrawn = HashMap<Ability, Int>()
        var prompt: Pair<AbilityPromptId, Ability>? = null
        var files: FilesRun? = null
        var clipboard: ClipRun? = null
        var link: LinkRun? = null
        var clipboardOpens = 0
    }

    private val abilities = Abilities(RememberedDevices { false })
    private val grants = LinkGrants { id, a -> abilities.isGranted(id, Ability.fromWire(a.wire) ?: return@LinkGrants false) }
    private val rules = QuickSend()
    private val linkPrompt = LinkPrompt()
    private val peers = LinkedHashMap<ConnectionId, Peer>()
    private val flags = ConcurrentHashMap<ConnectionId, Flags>()
    private var nextOffer = 0L
    private var view = LinksView()
    private var published = LinksView()

    /** The gate's senders on screen. A sender that left ends here too. */
    fun admittedChanged(admitted: List<Admitted>) {
        val now = admitted.associateBy { it.connection }
        for (gone in peers.keys.filter { it !in now }) endSession(gone)
        for (a in admitted) {
            val peer = peers.getOrPut(a.connection) { Peer(a.connection, a.displayName, a.viaRelay) }
            peer.name = a.displayName
            flags.putIfAbsent(a.connection, Flags())
        }
    }

    /**
     * The data channel accept rule, on libwebrtc's thread: true only for an
     * admitted sender, and only while a person's yes to that ability stands.
     */
    fun accepts(connection: ConnectionId, label: String): Boolean {
        val f = flags[connection] ?: return false
        return when (label) {
            LinkAbility.FILES.wire -> f.files.get()
            LinkAbility.CLIPBOARD.wire -> f.clipboard.get()
            LinkAbility.LINK.wire -> f.link.get()
            else -> false
        }
    }

    /** An ability message from an admitted sender (the gate checked). */
    fun onAbility(connection: ConnectionId, message: AbilityMessage) {
        val peer = peers[connection] ?: return
        val ability = message.ability
        if (ability == null || ability !in SUPPORTED) {
            message.unsupportedReply()?.let { reply(connection, it) }
            return
        }
        when (message.action) {
            AbilityAction.Request -> requested(peer, ability)
            AbilityAction.Stop -> {
                log("sender stopped ${ability.wire}")
                if (peer.prompt?.second == ability) {
                    val n = (peer.withdrawn[ability] ?: 0) + 1
                    peer.withdrawn[ability] = n
                    if (n >= MAX_WITHDRAWN_QUESTIONS) peer.denied += ability
                }
                stop(peer, ability)
            }
            // Only a receiver grants or denies; an action this build does not know is ignored.
            AbilityAction.Grant, is AbilityAction.Deny, AbilityAction.Unknown -> {}
        }
        publish()
    }

    private fun requested(peer: Peer, ability: Ability) {
        if (ability in peer.denied) return answer(peer, ability, AbilityAction.Deny(AbilityDenyReason.DENIED))
        when (val r = abilities.request(peer.key, peer.name, ability, Scope.SESSION)) {
            is RequestResult.Prompted -> {
                log("sender asks for ${ability.wire}; asking the user")
                peer.prompt = r.prompt.id to ability
            }
            is RequestResult.Refused -> when (r.error) {
                // It asked again after a yes: say yes again, ask nobody.
                RequestError.AlreadyGranted -> answer(peer, ability, AbilityAction.Grant)
                // Its own question for this ability, asked twice, waits; anything else on screen is busy.
                RequestError.Busy -> if (peer.prompt?.second != ability) {
                    answer(peer, ability, AbilityAction.Deny(AbilityDenyReason.BUSY))
                }
                else -> answer(peer, ability, AbilityAction.Deny(AbilityDenyReason.OTHER))
            }
        }
    }

    /** The person answered the ability question named by [prompt]. */
    fun decideAbility(connection: ConnectionId, prompt: AbilityPromptId, allow: Boolean) {
        val peer = peers[connection] ?: return
        val (open, ability) = peer.prompt ?: return
        if (open != prompt) return
        peer.prompt = null
        when (abilities.decide(prompt, allow)) {
            is Outcome.Granted -> {
                log("user allowed ${ability.wire}")
                flags[connection]?.of(ability)?.set(true)
                answer(peer, ability, AbilityAction.Grant)
            }
            is Outcome.Denied -> {
                log("user did not allow ${ability.wire}")
                peer.denied += ability
                answer(peer, ability, AbilityAction.Deny(AbilityDenyReason.DENIED))
            }
            Outcome.Stale -> answer(peer, ability, AbilityAction.Deny(AbilityDenyReason.OTHER))
        }
        publish()
    }

    /** A channel the accept rule kept, now on the links thread. */
    fun onChannel(connection: ConnectionId, channel: DataChannel) {
        val peer = peers[connection]
        val ability = Ability.fromWire(channel.label)
        // The grant may have ended while the channel was opening.
        if (peer == null || ability == null || ability !in SUPPORTED || !abilities.isGranted(peer.key, ability)) {
            channel.close()
            return
        }
        when (ability) {
            Ability.FILES -> openFiles(peer, channel)
            Ability.CLIPBOARD -> openClipboard(peer, channel)
            Ability.LINK -> openLink(peer, channel)
            else -> channel.close()
        }
        publish()
    }

    /** A kept channel closed, by either end. */
    fun channelClosed(connection: ConnectionId, channel: DataChannel) {
        val peer = peers[connection] ?: return
        peer.files?.takeIf { it.channel === channel }?.let { run ->
            if (!run.receiver.isOver) {
                run.driver.end()
                showTransfer(peer, TransferStage.Ended("The connection closed before all files arrived."))
            }
            finishFiles(peer, run)
        }
        peer.clipboard?.takeIf { it.channel === channel }?.let {
            it.driver.stop()
            peer.clipboard = null
        }
        peer.link?.takeIf { it.channel === channel }?.let { peer.link = null }
        publish()
    }

    // ── Quick Send ──

    private fun openFiles(peer: Peer, channel: DataChannel) {
        val old = peer.files
        if (old != null && !old.receiver.isOver) {
            // One `files` channel at a time; this replaces only a transfer that is over.
            channel.close()
            return
        }
        if (old != null) finishFiles(peer, old)
        val dir = try {
            files.newTransferDir()
        } catch (e: IOException) {
            log("quick send: no folder for the transfer (${e.javaClass.simpleName})")
            channel.close()
            return
        }
        val receiver = Receiver(StagingSink(dir, log), peer.key, peer.name)
        val run = FilesRun(channel, receiver, dir)
        run.driver = FilesReceiveChannel(channel, receiver, rules, grants, clock) { onFilesEvent(peer, run, it) }
        peer.files = run
        // A frame that crosses our last answer is dropped, not answered with a close (files.rs).
        channel.setOnMessage { message -> if (!receiver.isOver) run.driver.onMessage(message) }
    }

    private fun onFilesEvent(peer: Peer, run: FilesRun, event: ReceiverEvent) {
        if (peer.files !== run) return
        when (event) {
            // Progress is drawn by [tick], not once per 16 KiB frame.
            ReceiverEvent.Nothing, is ReceiverEvent.FileSaved -> {}
            is ReceiverEvent.Offer -> {
                run.total = event.offer.totalBytes
                run.offer = ++nextOffer
                val names = event.offer.files.take(NAMES_SHOWN)
                showTransfer(
                    peer,
                    TransferStage.Offered(run.offer, event.offer.text, names, event.offer.files.size, event.offer.totalBytes),
                )
            }
            is ReceiverEvent.Done -> {
                log("quick send: ${event.files} file(s) received and verified")
                showTransfer(peer, TransferStage.Saving)
            }
            ReceiverEvent.Cancelled -> if (run.receiver.written > 0uL) {
                showTransfer(peer, TransferStage.Ended("Cancelled. Files that had fully arrived are kept."))
            } else {
                clearOffer(peer)
            }
            is ReceiverEvent.Failed -> {
                log("quick send: transfer failed (${event.code.wire})")
                showTransfer(peer, TransferStage.Ended(failureText(event.code)))
            }
            ReceiverEvent.CloseChannel -> {
                log("quick send: the sender broke the transfer rules; closing the channel")
                clearOffer(peer)
            }
        }
        if (run.receiver.isOver) {
            if (run.overSince == null) run.overSince = clock.nowMs()
            finishFiles(peer, run, keepChannel = event != ReceiverEvent.CloseChannel)
        }
        publish()
    }

    /** The person answered the offer numbered [offer]. */
    fun decideTransfer(connection: ConnectionId, offer: Long, allow: Boolean) {
        val peer = peers[connection] ?: return
        val run = peer.files?.takeIf { it.offer == offer && !it.receiver.isOver } ?: return
        run.driver.decide(allow)
        if (allow && !run.receiver.isOver) showTransfer(peer, TransferStage.Receiving(0uL, run.total))
        publish()
    }

    /** The person pressed Cancel on a running or offered transfer. */
    fun cancelTransfer(connection: ConnectionId) {
        val peer = peers[connection] ?: return
        val run = peer.files?.takeIf { !it.receiver.isOver } ?: return
        run.driver.cancel()
        onFilesEvent(peer, run, ReceiverEvent.Cancelled)
    }

    /** The person dismissed a transfer's result. */
    fun dismissTransfer() {
        if (view.transfer?.stage is TransferStage.Saved || view.transfer?.stage is TransferStage.Ended) {
            view = view.copy(transfer = null)
            publish()
        }
    }

    /**
     * The transfer is over: the verified files are exported and its folder goes.
     * The channel stays a moment for the sender to close it ([tick] closes it
     * after [CLOSE_AFTER_MS]), unless [keepChannel] is false.
     */
    private fun finishFiles(peer: Peer, run: FilesRun, keepChannel: Boolean = false) {
        if (!keepChannel) {
            run.channel.setOnMessage(null)
            run.channel.close()
            if (peer.files === run) peer.files = null
        }
        if (run.finished) return
        run.finished = true
        val saving = view.transfer?.connection == peer.connection && view.transfer?.stage == TransferStage.Saving
        files.finish(run.dir) { exported ->
            post {
                if (saving && view.transfer?.stage == TransferStage.Saving) {
                    val stage = if (exported.failed) {
                        TransferStage.Ended("The files arrived but could not be saved in ${exported.where}. The disk may be full.")
                    } else {
                        TransferStage.Saved(exported.files, exported.where)
                    }
                    view = view.copy(transfer = TransferView(peer.connection, peer.name, stage, peer.viaRelay))
                    publish()
                }
            }
        }
    }

    private fun showTransfer(peer: Peer, stage: TransferStage) {
        val shown = view.transfer
        // Never over another sender's transfer that waits for an answer or runs.
        val taken = shown != null && shown.connection != peer.connection &&
            (shown.stage is TransferStage.Offered || shown.stage is TransferStage.Receiving)
        if (!taken) view = view.copy(transfer = TransferView(peer.connection, peer.name, stage, peer.viaRelay))
    }

    private fun clearOffer(peer: Peer) {
        val shown = view.transfer ?: return
        if (shown.connection == peer.connection && (shown.stage is TransferStage.Offered || shown.stage is TransferStage.Receiving)) {
            view = view.copy(transfer = null)
        }
    }

    // ── Shared Clipboard ──

    private fun openClipboard(peer: Peer, channel: DataChannel) {
        if (peer.clipboard != null) {
            log("a second clipboard channel was opened; closing it")
            channel.close()
            return
        }
        peer.clipboardOpens++
        if (peer.clipboardOpens > MAX_CLIPBOARD_CHANNELS_PER_CAST) {
            log("too many clipboard channels in one cast; sharing is stopped")
            channel.close()
            peer.denied += Ability.CLIPBOARD
            stopAndTell(peer.connection, Ability.CLIPBOARD)
            return
        }
        lateinit var run: ClipRun
        val driver = ClipboardChannel(
            channel,
            ClipboardLink(peer.key, ClipboardMode.ON_DEMAND),
            grants,
            clock,
            onText = { text ->
                platform.putOnClipboard(text)
                note("Text from ${peer.name} is on this device's clipboard.")
            },
            onEnded = { why ->
                if (peer.clipboard === run) peer.clipboard = null
                when (why) {
                    ClipboardEnded.BROKE_THE_RULES -> {
                        log("the sender broke the clipboard rules; sharing is stopped")
                        peer.denied += Ability.CLIPBOARD
                        stopAndTell(peer.connection, Ability.CLIPBOARD)
                    }
                    ClipboardEnded.TOO_MANY_REFUSED -> {
                        note("Too much text from ${peer.name} was refused; clipboard sharing is off.")
                        stopAndTell(peer.connection, Ability.CLIPBOARD)
                    }
                    ClipboardEnded.CLOSED_BY_PEER -> {}
                }
                publish()
            },
        )
        run = ClipRun(channel, driver)
        peer.clipboard = run
        driver.attach()
    }

    /**
     * The person pressed "Send clipboard"; [text] is what the screen read from
     * this device's clipboard just then, [sensitive] its sensitive mark.
     */
    fun sendClipboard(connection: ConnectionId, text: String?, sensitive: Boolean) {
        val peer = peers[connection] ?: return
        val run = peer.clipboard
        if (run == null) {
            note("Clipboards are no longer shared with that device.")
        } else if (text == null) {
            note(refusalText(Refused.EMPTY))
        } else {
            val item = ClipboardItem(
                "text/plain;charset=utf-8",
                text.toByteArray(StandardCharsets.UTF_8),
                SourceHints(concealed = sensitive),
            )
            when (val why = run.driver.sendNow(item)) {
                null -> {
                    log("sending clipboard text")
                    note("Sending the clipboard to ${peer.name}.")
                }
                else -> note(refusalText(why))
            }
        }
        publish()
    }

    // ── Pick Up ──

    private fun openLink(peer: Peer, channel: DataChannel) {
        if (peer.link != null) {
            channel.close()
            return
        }
        val run = LinkRun(channel)
        peer.link = run
        channel.setOnMessage { onLinkMessage(peer, run, it) }
    }

    private fun onLinkMessage(peer: Peer, run: LinkRun, message: ByteArray) {
        if (peer.link !== run) return
        val raw = if (message.size > MAX_LINK_BYTES) null else strictUtf8(message)
        val result = if (raw == null) null else linkPrompt.offer(grants, peer.key, peer.name, raw)
        when {
            result is LinkOfferResult.Prompted -> {
                run.refusedInARow = 0
                val o = result.offer
                view = view.copy(link = LinkView(peer.connection, o.id, o.text, o.url, o.lookAlikeWarning, o.localNetworkWarning, peer.viaRelay))
            }
            // Another link waits; it is never replaced. Busy is not the sender's fault.
            result is LinkOfferResult.Refused && result.error == LinkOfferError.Busy -> {}
            else -> {
                val reason = (result as? LinkOfferResult.Refused)?.error
                    ?.let { (it as? LinkOfferError.InvalidLink)?.error?.reason }
                    ?: "the link is not a valid web address"
                note("A link from ${peer.name} was refused: $reason.")
                if (++run.refusedInARow >= MAX_BAD_LINKS_IN_A_ROW) {
                    log("too many refused links in a row; closing the link channel")
                    peer.denied += Ability.LINK
                    stopAndTell(peer.connection, Ability.LINK)
                }
            }
        }
        publish()
    }

    /** The person pressed Open or Dismiss on the link named [id]. */
    fun decideLink(id: LinkPromptId, allow: Boolean) {
        if (view.link?.id != id) return
        view = view.copy(link = null)
        when (val outcome = linkPrompt.decide(grants, platform.opener, id, allow)) {
            LinkOutcome.Opened -> log("link opened after Open")
            is LinkOutcome.OpenFailed -> note("The link could not be opened: ${outcome.reason}.")
            LinkOutcome.Dismissed, LinkOutcome.Stale -> {}
        }
        publish()
    }

    // ── Stop and the end ──

    /** Stop pressed here for one ability of one sender: it ends, and the sender may not ask again this cast. */
    /** Shows [text] (fixed words and counts, never a name) in the note line. */
    fun notice(text: String) {
        note(text)
        publish()
    }

    /**
     * Stop pressed here for one ability of one sender: it ends, the sender is told, and that ability is refused for the rest of the cast.
     */
    fun stopByUser(connection: ConnectionId, ability: Ability) {
        val peer = peers[connection] ?: return
        peer.denied += ability
        stopAndTell(connection, ability)
        publish()
    }

    private fun stopAndTell(connection: ConnectionId, ability: Ability) {
        val peer = peers[connection] ?: return
        stop(peer, ability)
        answer(peer, ability, AbilityAction.Stop)
    }

    /** The grant goes, its question goes, and its channel closes. The cast and other abilities carry on. */
    private fun stop(peer: Peer, ability: Ability) {
        flags[peer.connection]?.of(ability)?.set(false)
        abilities.stop(peer.key, ability)
        if (peer.prompt?.second == ability) {
            peer.prompt = null
            if (abilities.prompt?.let { it.deviceId == peer.key && it.ability == ability } == true) abilities.withdraw(peer.key)
        }
        when (ability) {
            Ability.FILES -> peer.files?.let { run ->
                if (!run.receiver.isOver) {
                    run.driver.end()
                    if (run.receiver.written == 0uL) {
                        clearOffer(peer)
                    } else {
                        showTransfer(peer, TransferStage.Ended("Stopped before all files arrived."))
                    }
                }
                finishFiles(peer, run)
            }
            Ability.CLIPBOARD -> peer.clipboard?.let { run ->
                peer.clipboard = null
                run.driver.stop()
            }
            Ability.LINK -> {
                linkPrompt.endSession(peer.key)
                if (view.link?.connection == peer.connection) view = view.copy(link = null)
                peer.link?.let { run ->
                    peer.link = null
                    run.channel.setOnMessage(null)
                    run.channel.close()
                }
            }
            else -> {}
        }
    }

    /** The session of [connection] is over, by any route. */
    fun endSession(connection: ConnectionId) {
        val peer = peers[connection] ?: return
        for (a in SUPPORTED) stop(peer, a)
        abilities.endSession(peer.key)
        peers.remove(connection)
        flags.remove(connection)
        publish()
    }

    /** Receiving stopped: [endSession] for every sender. */
    fun endAll() {
        for (connection in peers.keys.toList()) endSession(connection)
    }

    /** Every 200 ms or so: stalled transfers fail, busy channels are retried, finished channels close. */
    fun tick() {
        val now = clock.nowMs()
        for (peer in peers.values.toList()) {
            peer.files?.let { run ->
                if (!run.receiver.isOver) {
                    run.driver.tick()
                    run.driver.retry()
                    if (!run.receiver.isOver && run.receiver.written > 0uL) {
                        showTransfer(peer, TransferStage.Receiving(run.receiver.written, run.total))
                    }
                } else {
                    run.driver.retry()
                    val since = run.overSince ?: now.also { run.overSince = it }
                    if (now - since >= CLOSE_AFTER_MS) finishFiles(peer, run)
                }
            }
            peer.clipboard?.driver?.flush()
        }
        publish()
    }

    private fun answer(peer: Peer, ability: Ability, action: AbilityAction) {
        reply(peer.connection, SignalingMessage.Ability(AbilityMessage(ability.wire, action)))
    }

    private fun note(text: String) {
        view = view.copy(note = text)
    }

    private fun publish() {
        val prompt = abilities.prompt
        val question = prompt?.let { p ->
            val peer = peers.values.firstOrNull { it.key == p.deviceId } ?: return@let null
            AbilityQuestion(peer.connection, p.id, p.ability, p.text, peer.viaRelay)
        }
        val grantViews = peers.values.flatMap { peer ->
            SUPPORTED.filter { abilities.isGranted(peer.key, it) }.map {
                GrantView(peer.connection, peer.name, it, connected = it != Ability.CLIPBOARD || peer.clipboard != null)
            }
        }
        view = view.copy(question = question, grants = grantViews)
        if (view != published) {
            published = view
            onChange(view)
        }
    }

    /** The view now (links thread). */
    val current: LinksView get() = view

    override fun toString() = "LinksHub(peers: ${peers.size})"

    companion object {
        val SUPPORTED = listOf(Ability.FILES, Ability.CLIPBOARD, Ability.LINK)

        /** files.rs `MAX_WITHDRAWN_QUESTIONS`. */
        const val MAX_WITHDRAWN_QUESTIONS = 3

        /** files.rs `NAMES_SHOWN`. */
        const val NAMES_SHOWN = 8

        /** files.rs `CLOSE_AFTER`. */
        const val CLOSE_AFTER_MS = 5_000L

        /** clipboard.rs `MAX_CHANNELS_PER_CAST`. */
        const val MAX_CLIPBOARD_CHANNELS_PER_CAST = 20

        /** Refused links in a row before the link channel closes (clipboard's `MAX_BAD_ITEMS_IN_A_ROW`). */
        const val MAX_BAD_LINKS_IN_A_ROW = 3

        /** A link of [MAX_LINK_CHARS] characters in UTF-8 at the most; longer is refused unread. */
        const val MAX_LINK_BYTES = MAX_LINK_CHARS * 4

        private fun strictUtf8(bytes: ByteArray): String? = try {
            StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(java.nio.ByteBuffer.wrap(bytes))
                .toString()
        } catch (_: CharacterCodingException) {
            null
        }

        /** files.rs `failure_text`, with Downloads as this app says it. */
        fun failureText(code: FailCode): String = when (code) {
            FailCode.OFFER -> "The files were refused: too many, too large, or a name that is not allowed."
            FailCode.BUSY -> "Another transfer is running. Try again when it is over."
            FailCode.OVERRUN, FailCode.SHORT, FailCode.BAD_CHECKSUM -> "A file did not arrive as announced, so it was not kept."
            FailCode.STALLED -> "The sender went quiet, so the transfer was stopped."
            FailCode.DISK -> "A file could not be saved. The device may be full."
            FailCode.PROTOCOL, FailCode.OTHER -> "The transfer was stopped because of an error."
        }

        /** clipboard.rs `refusal_text`. */
        fun refusalText(why: Refused): String = when (why) {
            Refused.EMPTY -> "The clipboard has no text to send."
            Refused.TOO_LARGE -> "The text on the clipboard is too long to send (64 KB at most)."
            Refused.NOT_TEXT, Refused.NOT_UTF8 -> "Only plain text can be sent."
            Refused.CONTROL_CHARACTERS -> "The text has control characters that cannot be sent. Copy it as plain text."
            Refused.ECHO -> "That text was just shared; it was not sent again."
            Refused.RATE_LIMITED -> "Too many sends in a short time. Wait a few seconds."
            Refused.SENSITIVE -> "That copy is marked as sensitive and was not sent."
            Refused.NOT_ALLOWED, Refused.OFF, Refused.WAITING_FOR_REQUEST -> "Clipboards are no longer shared with that device."
        }
    }
}
