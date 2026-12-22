package org.openplay.core.links.files

import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.since
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName
import java.nio.charset.StandardCharsets
import java.security.MessageDigest

// The one incoming transfer and its state machine (quick_send/transfer.rs).
// Pure: no disk, no clock of its own, no network. Each transfer needs a
// person's Allow, even under an "always" Files grant; no timeout accepts.

/** Names one transfer. Minted here, never taken from the sender. */
@JvmInline
value class TransferId(val value: Long)

/** Why a transfer ended badly. */
enum class FailReason { OVERRUN, SHORT, BAD_CHECKSUM, STALLED, CANCELLED }

/** What a transfer is doing. [Declined], [Verified] and [Failed] are final. */
sealed class TransferState {
    object Offered : TransferState() { override fun toString() = "Offered" }
    object Accepted : TransferState() { override fun toString() = "Accepted" }
    object Receiving : TransferState() { override fun toString() = "Receiving" }
    object Declined : TransferState() { override fun toString() = "Declined" }
    object Verified : TransferState() { override fun toString() = "Verified" }
    data class Failed(val reason: FailReason) : TransferState()
}

/** Limits checked on the offer, before anyone is asked (`Limits::default()`). */
data class Limits(
    val maxFiles: Int = 100,
    val maxTotalBytes: ULong = 2uL * 1024uL * 1024uL * 1024uL,
    val maxNameBytes: Int = MAX_NAME_BYTES,
    /** Most names in one file's path: its folders plus the file name. */
    val maxDepth: Int = 8,
    /** Most bytes in one file's whole path, counting one byte between names. */
    val maxPathBytes: Int = 1024,
    /** A file in progress with no byte for this long fails. An offer waiting for a person has no limit. */
    val stallMs: Long = 60_000,
)

/** One file as announced. toString never shows its name. */
class FileOffer(dir: List<String>, val name: String, val size: ULong, sha256: ByteArray) {
    val dir: List<String> = dir.toList()
    internal val digest: ByteArray = sha256.copyOf()
    override fun toString() = "FileOffer { .. }"
}

/** What to put on screen for a pending offer. toString never shows a name. */
class IncomingOffer internal constructor(
    val id: TransferId,
    /** "<name> (name chosen by the sender) wants to send you 2 files (1500 bytes)". */
    val text: String,
    /** The sanitised paths that will be used, joined with `/` for showing only, and their sizes. */
    val files: List<Pair<String, ULong>>,
    val totalBytes: ULong,
) {
    override fun toString() = "IncomingOffer { .. }"
}

/** Why an offer got no prompt (`OfferError`). */
sealed class OfferError(val rustName: String) {
    object Busy : OfferError("Busy")
    object NotGranted : OfferError("NotGranted")
    object InvalidName : OfferError("InvalidName")
    object NoFiles : OfferError("NoFiles")
    object TooManyFiles : OfferError("TooManyFiles")
    object TooBig : OfferError("TooBig")
    data class FileName(val error: NameError) : OfferError("FileName(${error.rustName})")
    object TooDeep : OfferError("TooDeep")
    object PathTooLong : OfferError("PathTooLong")

    override fun toString() = rustName
}

/** What a person's answer did. */
enum class Decision { ACCEPTED, DECLINED, STALE }

/** Why a call during receiving did not go through. */
sealed class ReceiveError {
    object Stale : ReceiveError() { override fun toString() = "Stale" }
    object WrongState : ReceiveError() { override fun toString() = "WrongState" }
    data class Failed(val reason: FailReason) : ReceiveError()
}

/** The file the caller may now create a temporary file for. */
class StartedFile internal constructor(val index: Int, val dir: List<String>, val name: String, val size: ULong) {
    override fun toString() = "StartedFile(index: $index, size: $size, ..)"
}

/** A file that arrived whole with the right checksum. Only now may the temp file be installed. */
class VerifiedFile internal constructor(
    val index: Int,
    val dir: List<String>,
    val name: String,
    /** This was the last file: the transfer is Verified and the slot is free. */
    val transferDone: Boolean,
) {
    override fun toString() = "VerifiedFile(index: $index, transferDone: $transferDone, ..)"
}

/** Either a value or a [ReceiveError]. */
sealed class Step<out T> {
    data class Ok<T>(val value: T) : Step<T>()
    data class Err(val error: ReceiveError) : Step<Nothing>()
}

/** Either an offer or an [OfferError]. */
sealed class OfferResult {
    class Ok(val offer: IncomingOffer) : OfferResult()
    data class Err(val error: OfferError) : OfferResult()
}

private class Entry(val dir: List<String>, val name: String, val size: ULong, val sha256: ByteArray)

private class Active(
    val id: TransferId,
    val deviceId: String,
    val files: List<Entry>,
    var state: TransferState,
    var next: Int,
    var received: ULong,
    var hasher: MessageDigest,
    var lastProgress: Long,
)

/** The one incoming Quick Send transfer (`QuickSend`). One at a time; a second offer gets Busy. */
class QuickSend(private val limits: Limits = Limits()) {
    private var active: Active? = null
    private var closed: Pair<TransferId, TransferState>? = null
    private var nextId = 0L

    val isBusy: Boolean get() = active != null

    /** The state of transfer [id]: its live state, or its final one if it was the most recent to end. */
    fun state(id: TransferId): TransferState? {
        active?.let { if (it.id == id) return it.state }
        closed?.let { if (it.first == id) return it.second }
        return null
    }

    /** A device announces files. Needs its Files grant; limits and every name are checked here. */
    fun offer(grants: LinkGrants, deviceId: String, displayName: String, files: List<FileOffer>, now: Long): OfferResult {
        fun no(error: OfferError) = OfferResult.Err(error)
        if (!grants.isGranted(deviceId, LinkAbility.FILES)) return no(OfferError.NotGranted)
        if (active != null) return no(OfferError.Busy)
        try {
            checkName("display_name", displayName)
            checkName("device_id", deviceId)
        } catch (_: ValidationException) {
            return no(OfferError.InvalidName)
        }
        if (files.isEmpty()) return no(OfferError.NoFiles)
        if (files.size > limits.maxFiles) return no(OfferError.TooManyFiles)
        var total = 0uL
        val entries = ArrayList<Entry>(files.size)
        for (f in files) {
            val sum = total + f.size
            if (sum < total) return no(OfferError.TooBig) // overflow
            total = sum
            if (total > limits.maxTotalBytes) return no(OfferError.TooBig)
            val name = when (val n = checkedName(f.name)) {
                is SanitizedName.Ok -> n.name
                is SanitizedName.Refused -> return no(OfferError.FileName(n.error))
            }
            if (f.dir.size >= limits.maxDepth) return no(OfferError.TooDeep)
            val dir = ArrayList<String>(f.dir.size)
            for (folder in f.dir) {
                when (val n = checkedName(folder)) {
                    is SanitizedName.Ok -> dir.add(n.name)
                    is SanitizedName.Refused -> return no(OfferError.FileName(n.error))
                }
            }
            // One byte between names, as a path would have.
            val pathBytes = dir.sumOf { utf8Len(it) + 1 } + utf8Len(name)
            if (pathBytes > limits.maxPathBytes) return no(OfferError.PathTooLong)
            entries.add(Entry(dir, name, f.size, f.digest))
        }
        nextId++
        val id = TransferId(nextId)
        val count = entries.size
        val text = "$displayName (name chosen by the sender) wants to send you $count file${if (count == 1) "" else "s"} ($total bytes)"
        val shown = entries.map { e ->
            val path = if (e.dir.isEmpty()) e.name else e.dir.joinToString("/") + "/" + e.name
            path to e.size
        }
        active = Active(id, deviceId, entries, TransferState.Offered, 0, 0uL, sha256(), now)
        return OfferResult.Ok(IncomingOffer(id, text, shown, total))
    }

    /** The person answered. Only an open Offered transfer can be accepted, and the grant is checked again. */
    fun decide(grants: LinkGrants, id: TransferId, allow: Boolean, now: Long): Decision {
        val a = active?.takeIf { it.id == id && it.state == TransferState.Offered } ?: return Decision.STALE
        if (allow && grants.isGranted(a.deviceId, LinkAbility.FILES)) {
            a.state = TransferState.Accepted
            a.lastProgress = now
            return Decision.ACCEPTED
        }
        close(TransferState.Declined)
        return Decision.DECLINED
    }

    /** Start the next file. The caller then creates its temp file. */
    fun beginFile(id: TransferId, now: Long): Step<StartedFile> {
        val a = get(id) ?: return Step.Err(ReceiveError.Stale)
        if (a.state != TransferState.Accepted) return Step.Err(ReceiveError.WrongState)
        val e = a.files[a.next]
        a.state = TransferState.Receiving
        a.received = 0uL
        a.hasher = sha256()
        a.lastProgress = now
        return Step.Ok(StartedFile(a.next, e.dir, e.name, e.size))
    }

    /** Bytes of the current file. More than the announced size fails the whole transfer at once. */
    fun chunk(id: TransferId, data: ByteArray, now: Long): ReceiveError? {
        val a = get(id) ?: return ReceiveError.Stale
        if (a.state != TransferState.Receiving) return ReceiveError.WrongState
        val size = a.files[a.next].size
        val newTotal = a.received + data.size.toULong()
        if (newTotal < a.received || newTotal > size) return fail(FailReason.OVERRUN)
        a.received = newTotal
        a.hasher.update(data)
        // An empty chunk is not progress: it must not hold the one slot open.
        if (data.isNotEmpty()) a.lastProgress = now
        return null
    }

    /** The sender says the current file is complete. Size and SHA-256 are checked here. */
    fun endFile(id: TransferId): Step<VerifiedFile> {
        val a = get(id) ?: return Step.Err(ReceiveError.Stale)
        if (a.state != TransferState.Receiving) return Step.Err(ReceiveError.WrongState)
        val e = a.files[a.next]
        if (a.received != e.size) return Step.Err(fail(FailReason.SHORT))
        val digest = a.hasher.digest()
        if (!MessageDigest.isEqual(digest, e.sha256)) return Step.Err(fail(FailReason.BAD_CHECKSUM))
        val index = a.next
        a.next++
        val done = a.next == a.files.size
        if (done) close(TransferState.Verified) else a.state = TransferState.Accepted
        return Step.Ok(VerifiedFile(index, e.dir, e.name, done))
    }

    /** Time passes. A file in progress with no byte for `stallMs` fails. An offer waiting for a person is never touched. */
    fun tick(now: Long): FailReason? {
        val a = active ?: return null
        val waitingOnSender = a.state == TransferState.Accepted || a.state == TransferState.Receiving
        if (waitingOnSender && since(now, a.lastProgress) >= limits.stallMs.toULong()) {
            close(TransferState.Failed(FailReason.STALLED))
            return FailReason.STALLED
        }
        return null
    }

    /** The sender withdrew transfer [id]. True if it was the open one. */
    fun cancel(id: TransferId): Boolean = endMatching { it.id == id }

    /** The session with [deviceId] ended, or Stop was pressed for it. Another device's transfer stays. */
    fun endSession(deviceId: String): Boolean = endMatching { it.deviceId == deviceId }

    private fun endMatching(f: (Active) -> Boolean): Boolean {
        val a = active?.takeIf(f) ?: return false
        close(if (a.state == TransferState.Offered) TransferState.Declined else TransferState.Failed(FailReason.CANCELLED))
        return true
    }

    private fun checkedName(raw: String): SanitizedName {
        val n = sanitizeFileName(raw)
        if (n is SanitizedName.Ok && utf8Len(n.name) > limits.maxNameBytes) return SanitizedName.Refused(NameError.TOO_LONG)
        return n
    }

    private fun get(id: TransferId): Active? = active?.takeIf { it.id == id }

    private fun fail(reason: FailReason): ReceiveError {
        close(TransferState.Failed(reason))
        return ReceiveError.Failed(reason)
    }

    private fun close(state: TransferState) {
        active?.let { closed = it.id to state }
        active = null
    }

    override fun toString() = "QuickSend { .. }"
}

internal fun sha256(): MessageDigest = MessageDigest.getInstance("SHA-256")

private fun utf8Len(s: String): Int = s.toByteArray(StandardCharsets.UTF_8).size
