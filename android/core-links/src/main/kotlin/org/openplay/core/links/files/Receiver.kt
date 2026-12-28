package org.openplay.core.links.files

import org.openplay.core.links.LinkGrants
import java.io.IOException

/** Most bytes of offer frames accepted for one transfer (`MAX_OFFER_BYTES`). */
const val MAX_OFFER_BYTES: Int = 512 * 1024

/** How many written bytes between two `ack`s (`ACK_EVERY_BYTES`). */
const val ACK_EVERY_BYTES: Long = 64 * 1024

/** What a call changed, for the caller to act on (`ReceiverEvent`). */
sealed class ReceiverEvent {
    /** Nothing for the caller to do. */
    object Nothing : ReceiverEvent() { override fun toString() = "Nothing" }

    /** A complete offer passed the rules. Show it, ask a person, then call [Receiver.decide]. */
    class Offer(val offer: IncomingOffer) : ReceiverEvent() { override fun toString() = "Offer" }

    /** One file is verified and in place; [index] is its place in the offer. More files follow. */
    data class FileSaved(val index: Int) : ReceiverEvent()

    /** Every file is in place. The transfer is over. */
    data class Done(val files: Int) : ReceiverEvent()

    /** The sender withdrew, or a person declined. The transfer is over. */
    object Cancelled : ReceiverEvent() { override fun toString() = "Cancelled" }

    /** The transfer is over, with the reason sent to the sender. */
    data class Failed(val code: FailCode) : ReceiverEvent()

    /** The peer sent something that is not part of the protocol. Close the channel; nothing more is sent. */
    object CloseChannel : ReceiverEvent() { override fun toString() = "CloseChannel" }
}

/**
 * The receiving end of one transfer on one `files` channel (quick_send/receive.rs).
 * Frames in, files into a [FileSink], frames out through [takeOutgoing]. No
 * channel, clock or window of its own. Nothing is written before a person
 * accepts; every way a transfer ends badly deletes the file in progress.
 */
class Receiver(
    private val sink: FileSink,
    /** Those of the session this channel belongs to, never values from the channel. */
    private val deviceId: String,
    private val displayName: String,
) {
    private sealed class Stage {
        class Collecting(val files: MutableList<FileOffer> = ArrayList(), var bytes: Int = 0, var nextSeq: UInt = 0u) : Stage()
        class Offered(val id: TransferId) : Stage()
        class Receiving(val id: TransferId) : Stage()
        object Over : Stage()
    }

    private class OpenFile(val index: Int, val part: FileSink.PartFile)

    private var stage: Stage = Stage.Collecting()
    private var open: OpenFile? = null
    private val roots = HashMap<String, FileSink.Folder>()
    private var writtenBytes = 0uL
    private var acked = 0uL
    private var saved = 0
    private val outbox = ArrayList<ByteArray>()

    /** The frames to send to the peer, in order. Send all of them. */
    fun takeOutgoing(): List<ByteArray> = outbox.toList().also { outbox.clear() }

    /** File bytes written so far in this transfer. */
    val written: ULong get() = writtenBytes

    /** True once the transfer is over, for any reason. */
    val isOver: Boolean get() = stage is Stage.Over

    /** One message arrived on the channel. */
    fun onFrame(rules: QuickSend, grants: LinkGrants, message: ByteArray, now: Long): ReceiverEvent {
        val frame = try {
            Frame.decode(message)
        } catch (_: FrameException) {
            return close(rules)
        }
        return when (frame) {
            is Frame.Data -> onData(rules, frame.ref(), now)
            is Frame.ControlFrame -> when (val c = frame.control) {
                is Control.OfferPart -> onOfferPart(rules, c.seq, c.files, message.size)
                is Control.OfferEnd -> onOfferEnd(rules, grants, c.count, c.total, now)
                is Control.FileBegin -> onFileBegin(rules, c.index, now)
                is Control.FileEnd -> onFileEnd(rules, c.index)
                Control.Cancel -> {
                    if (isOver) return close(rules)
                    abandon(rules)
                    ReceiverEvent.Cancelled
                }
                // Only a receiver sends these. From a sender they are not protocol.
                Control.Accept, Control.Decline, is Control.Ack, is Control.FileOk, Control.Done, is Control.Fail -> close(rules)
            }
        }
    }

    /** A person answered the offer. */
    fun decide(rules: QuickSend, grants: LinkGrants, allow: Boolean, now: Long): ReceiverEvent {
        val s = stage as? Stage.Offered ?: return ReceiverEvent.Nothing
        return when (rules.decide(grants, s.id, allow, now)) {
            Decision.ACCEPTED -> {
                stage = Stage.Receiving(s.id)
                send(Control.Accept)
                ReceiverEvent.Nothing
            }
            Decision.DECLINED, Decision.STALE -> {
                stage = Stage.Over
                send(Control.Decline)
                ReceiverEvent.Cancelled
            }
        }
    }

    /** Time passed. A transfer with no byte for too long fails here. */
    fun tick(rules: QuickSend, now: Long): ReceiverEvent {
        if (stage !is Stage.Receiving) return ReceiverEvent.Nothing
        val reason = rules.tick(now) ?: return ReceiverEvent.Nothing
        return fail(rules, failCode(reason))
    }

    /** The person here pressed Cancel. Tells the sender and cleans up. */
    fun cancel(rules: QuickSend) {
        if (isOver) return
        send(Control.Cancel)
        abandon(rules)
    }

    /** The channel or the session is gone, or Stop was pressed. Cleans up and sends nothing. */
    fun end(rules: QuickSend) {
        if (!isOver) abandon(rules)
    }

    private fun onOfferPart(rules: QuickSend, seq: UInt, part: List<FileEntry>, frameBytes: Int): ReceiverEvent {
        val s = stage as? Stage.Collecting ?: return close(rules)
        if (seq != s.nextSeq) return close(rules)
        s.nextSeq++
        s.bytes += frameBytes
        if (s.bytes > MAX_OFFER_BYTES) return fail(rules, FailCode.OFFER)
        for (entry in part) {
            // The last name is the file, the ones before it its folders.
            if (entry.path.isEmpty()) return fail(rules, FailCode.OFFER)
            s.files.add(FileOffer(entry.path.dropLast(1), entry.path.last(), entry.size, entry.digestRef()))
        }
        return ReceiverEvent.Nothing
    }

    private fun onOfferEnd(rules: QuickSend, grants: LinkGrants, count: UInt, total: ULong, now: Long): ReceiverEvent {
        val s = stage as? Stage.Collecting ?: return close(rules)
        val files = s.files.toList()
        s.files.clear()
        // What the sender says it sent must be what arrived.
        var announced: ULong? = 0uL
        for (f in files) {
            val a = announced ?: break
            val sum = a + f.size
            announced = if (sum < a) null else sum
        }
        if (files.size.toUInt() != count || announced != total) return fail(rules, FailCode.OFFER)
        return when (val r = rules.offer(grants, deviceId, displayName, files, now)) {
            is OfferResult.Ok -> {
                stage = Stage.Offered(r.offer.id)
                ReceiverEvent.Offer(r.offer)
            }
            is OfferResult.Err -> fail(rules, if (r.error == OfferError.Busy) FailCode.BUSY else FailCode.OFFER)
        }
    }

    private fun onFileBegin(rules: QuickSend, index: UInt, now: Long): ReceiverEvent {
        val s = stage as? Stage.Receiving ?: return close(rules)
        if (open != null) return fail(rules, FailCode.PROTOCOL)
        val started = when (val r = rules.beginFile(s.id, now)) {
            is Step.Ok -> r.value
            is Step.Err -> return receiveError(rules, r.error)
        }
        // The rules number the files themselves. The sender's number is only checked against that.
        if (index.toLong() != started.index.toLong()) return fail(rules, FailCode.PROTOCOL)
        return try {
            open = OpenFile(started.index, sink.createTemp(folderFor(started.dir), s.id, started.index))
            ReceiverEvent.Nothing
        } catch (_: IOException) {
            fail(rules, FailCode.DISK)
        } catch (_: SecurityException) {
            fail(rules, FailCode.DISK)
        }
    }

    private fun onData(rules: QuickSend, bytes: ByteArray, now: Long): ReceiverEvent {
        val s = stage as? Stage.Receiving ?: return close(rules)
        val file = open ?: return fail(rules, FailCode.PROTOCOL)
        // The rules first: a byte over the announced size is never written.
        rules.chunk(s.id, bytes, now)?.let { return receiveError(rules, it) }
        try {
            file.part.write(bytes)
        } catch (_: IOException) {
            return fail(rules, FailCode.DISK)
        } catch (_: SecurityException) {
            return fail(rules, FailCode.DISK)
        }
        writtenBytes += bytes.size.toULong()
        if (writtenBytes - acked >= ACK_EVERY_BYTES.toULong()) ack()
        return ReceiverEvent.Nothing
    }

    private fun onFileEnd(rules: QuickSend, index: UInt): ReceiverEvent {
        val s = stage as? Stage.Receiving ?: return close(rules)
        val file = open ?: return fail(rules, FailCode.PROTOCOL)
        open = null
        if (index.toLong() != file.index.toLong()) {
            file.part.delete()
            return fail(rules, FailCode.PROTOCOL)
        }
        val verified = when (val r = rules.endFile(s.id)) {
            is Step.Ok -> r.value
            is Step.Err -> {
                file.part.delete()
                return receiveError(rules, r.error)
            }
        }
        try {
            file.part.install(verified.name)
        } catch (_: IOException) {
            file.part.delete()
            return fail(rules, FailCode.DISK)
        } catch (_: SecurityException) {
            file.part.delete()
            return fail(rules, FailCode.DISK)
        }
        saved++
        ack()
        send(Control.FileOk(index))
        if (verified.transferDone) {
            stage = Stage.Over
            send(Control.Done)
            return ReceiverEvent.Done(saved)
        }
        return ReceiverEvent.FileSaved(verified.index)
    }

    /** The base for a file sent by itself, or the named folders below a top folder made new for this transfer. */
    private fun folderFor(dir: List<String>): FileSink.Folder {
        if (dir.isEmpty()) return sink.base
        val top = dir.first()
        var folder = roots[top] ?: sink.createFolderRoot(top).also { roots[top] = it }
        for (name in dir.drop(1)) folder = sink.ensureSubdir(folder, name)
        return folder
    }

    private fun receiveError(rules: QuickSend, error: ReceiveError): ReceiverEvent = when (error) {
        is ReceiveError.Failed -> fail(rules, failCode(error.reason))
        ReceiveError.Stale, ReceiveError.WrongState -> fail(rules, FailCode.PROTOCOL)
    }

    /** Ends the transfer and tells the sender why. */
    private fun fail(rules: QuickSend, code: FailCode): ReceiverEvent {
        send(Control.Fail(code))
        abandon(rules)
        return ReceiverEvent.Failed(code)
    }

    /** Ends the transfer because the peer is not speaking the protocol. Nothing is sent. */
    private fun close(rules: QuickSend): ReceiverEvent {
        abandon(rules)
        return ReceiverEvent.CloseChannel
    }

    /** Frees the rules' slot if this transfer holds it, and deletes the file in progress. */
    private fun abandon(rules: QuickSend) {
        when (val s = stage) {
            is Stage.Offered -> rules.cancel(s.id)
            is Stage.Receiving -> rules.cancel(s.id)
            else -> {}
        }
        stage = Stage.Over
        open?.part?.delete()
        open = null
    }

    private fun ack() {
        acked = writtenBytes
        send(Control.Ack(writtenBytes))
    }

    private fun send(control: Control) {
        // A control frame this small always fits in one message.
        outbox.add(Frame.control(control))
    }

    override fun toString() = "Receiver { .. }"
}

private fun failCode(reason: FailReason): FailCode = when (reason) {
    FailReason.OVERRUN -> FailCode.OVERRUN
    FailReason.SHORT -> FailCode.SHORT
    FailReason.BAD_CHECKSUM -> FailCode.BAD_CHECKSUM
    FailReason.STALLED -> FailCode.STALLED
    // The sender is told with `cancel`, not `fail`; not reached, as in Rust.
    FailReason.CANCELLED -> FailCode.PROTOCOL
}
