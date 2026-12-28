package org.openplay.core.links.files

import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes

/** Most file bytes sent and not yet confirmed (`WINDOW_BYTES`). */
const val WINDOW_BYTES: Long = 512 * 1024

/** Folders deeper than this are refused before anything is read (`MAX_WALK_DEPTH`). */
private const val MAX_WALK_DEPTH = 32

/** Why a list of files could not be prepared (`PlanError`). Never holds a name or a path. */
enum class PlanError(val message: String) {
    EMPTY("nothing to send"),
    BAD_NAME("a file or folder has a name that cannot be sent"),
    TOO_DEEP("too many folders inside each other"),
    IO("the files could not be read"),
}

/** Thrown when a [SendPlan] cannot be made; [error] says why. */
class PlanException(val error: PlanError) : Exception(error.message)

/**
 * One file to send: where it goes at the receiver (folders, then the name),
 * its size and SHA-256, and how to read it. On Android the app builds these
 * from content URIs; [SendPlan.fromPaths] builds them from a folder on disk.
 */
class SendItem(path: List<String>, val size: Long, sha256: ByteArray, private val source: Source) {
    /** Opens the file to send it. */
    fun interface Source {
        /** A stream of the file, or `null` if it is no longer a plain file of [expectedSize] bytes. */
        fun open(expectedSize: Long): InputStream?
    }

    val path: List<String> = path.toList()
    internal val digest: ByteArray = sha256.copyOf()
    internal fun open(): InputStream? = try {
        source.open(size)
    } catch (_: IOException) {
        null
    } catch (_: SecurityException) {
        null
    }

    override fun toString() = "SendItem { .. }"
}

/** The files of one transfer, each with its size and checksum (`SendPlan`). */
class SendPlan private constructor(internal val files: List<SendItem>, val skipped: Int) {
    val fileCount: Int get() = files.size

    /** Their total size in bytes (saturating, as in Rust). */
    val totalBytes: ULong = files.fold(0uL) { sum, f -> (sum + f.size.toULong()).let { if (it < sum) ULong.MAX_VALUE else it } }

    override fun toString() = "SendPlan(files: ${files.size}, total: $totalBytes, skipped: $skipped)"

    companion object {
        /**
         * A plan of items already listed and hashed. Every name must be one the
         * receiver keeps as it is; one it would refuse or change is refused here.
         */
        fun of(items: List<SendItem>): SendPlan {
            if (items.isEmpty()) throw PlanException(PlanError.EMPTY)
            for (item in items) {
                if (item.path.isEmpty() || item.size < 0) throw PlanException(PlanError.BAD_NAME)
                item.path.forEach(::checkSendable)
            }
            return SendPlan(items.toList(), 0)
        }

        /**
         * Lists and hashes the files and folders at [paths] (`SendPlan::from_paths`).
         * A folder goes whole, under its own name, sorted by name. Links are never
         * followed and never sent, nor anything that is not a plain file. Reads
         * every file once: call it off the thread that draws.
         */
        fun fromPaths(paths: List<Path>): SendPlan {
            val items = ArrayList<SendItem>()
            var skipped = 0
            fun add(source: Path, path: List<String>, depth: Int) {
                // The link itself is looked at, never what it points to.
                val attrs = try {
                    Files.readAttributes(source, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
                } catch (_: IOException) {
                    throw PlanException(PlanError.IO)
                }
                when {
                    attrs.isRegularFile -> {
                        val (size, digest) = hashFile(source)
                        items.add(SendItem(path, size, digest, PathSource(source)))
                    }
                    attrs.isDirectory -> {
                        if (depth >= MAX_WALK_DEPTH) throw PlanException(PlanError.TOO_DEEP)
                        val children = try {
                            Files.newDirectoryStream(source).use { stream -> stream.toList() }
                        } catch (_: IOException) {
                            throw PlanException(PlanError.IO)
                        }
                        // Sorted by name bytes, so the same folder always gives the same offer.
                        for (child in children.sortedWith { a, b -> compareBytes(nameBytes(a), nameBytes(b)) }) {
                            add(child, path + nameOf(child), depth + 1)
                        }
                    }
                    else -> skipped++
                }
            }
            for (p in paths) add(p, listOf(nameOf(p)), 0)
            if (items.isEmpty()) throw PlanException(PlanError.EMPTY)
            return SendPlan(items, skipped)
        }

        private fun nameBytes(p: Path): ByteArray = (p.fileName?.toString() ?: "").toByteArray(Charsets.UTF_8)

        private fun compareBytes(a: ByteArray, b: ByteArray): Int {
            for (i in 0 until minOf(a.size, b.size)) {
                val d = (a[i].toInt() and 0xFF) - (b[i].toInt() and 0xFF)
                if (d != 0) return d
            }
            return a.size - b.size
        }

        /** The last name of [path], if the receiver would take it as it is. */
        private fun nameOf(path: Path): String {
            val name = path.fileName?.toString() ?: throw PlanException(PlanError.BAD_NAME)
            checkSendable(name)
            return name
        }

        private fun checkSendable(name: String) {
            val clean = sanitizeFileName(name)
            if (clean !is SanitizedName.Ok || clean.name != name) throw PlanException(PlanError.BAD_NAME)
        }

        private fun hashFile(path: Path): Pair<Long, ByteArray> {
            val hasher = sha256()
            var size = 0L
            try {
                Files.newInputStream(path, LinkOption.NOFOLLOW_LINKS).use { input ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        hasher.update(buffer, 0, read)
                        size += read
                    }
                }
            } catch (_: IOException) {
                throw PlanException(PlanError.IO)
            }
            return size to hasher.digest()
        }
    }
}

/** A file on disk, opened only if it is still a plain file of the size it had when hashed. */
private class PathSource(private val path: Path) : SendItem.Source {
    override fun open(expectedSize: Long): InputStream? {
        val attrs = Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
        if (!attrs.isRegularFile || attrs.size() != expectedSize) return null
        return Files.newInputStream(path, LinkOption.NOFOLLOW_LINKS)
    }
}

/** What a frame from the receiver changed (`SenderEvent`). */
sealed class SenderEvent {
    object Nothing : SenderEvent() { override fun toString() = "Nothing" }
    object Accepted : SenderEvent() { override fun toString() = "Accepted" }
    object Declined : SenderEvent() { override fun toString() = "Declined" }
    object Done : SenderEvent() { override fun toString() = "Done" }
    object Cancelled : SenderEvent() { override fun toString() = "Cancelled" }
    data class Failed(val code: FailCode) : SenderEvent()
    object CloseChannel : SenderEvent() { override fun toString() = "CloseChannel" }
}

/** A file is not what it was when it was hashed. The receiver has been told to cancel. */
class SourceChangedException : Exception("a file changed or could not be read while it was being sent")

/**
 * One outgoing transfer on one `files` channel (quick_send/send.rs). Hands out
 * one frame at a time through [nextFrame] and is told what comes back through
 * [onFrame]. Never more than [WINDOW_BYTES] of file data sent and not acked.
 */
class Sender(private val plan: SendPlan) {
    private sealed class Stage {
        object Offering : Stage()
        object AwaitingDecision : Stage()
        object Begin : Stage()
        class Data(val input: InputStream, var left: Long) : Stage()
        object End : Stage()
        object AwaitingDone : Stage()
        object Over : Stage()
    }

    /** Frames ready to go, next one last. */
    private val queue: MutableList<ByteArray> = offerFrames(plan).asReversed().toMutableList()
    private var stage: Stage = Stage.Offering
    private var next = 0
    private var sent = 0uL
    private var acked = 0uL
    private var confirmed = 0

    /** File bytes the receiver has confirmed, and the total. */
    val progress: Pair<ULong, ULong> get() = acked to plan.totalBytes

    /** True once the transfer is over, for any reason. */
    val isOver: Boolean get() = stage == Stage.Over && queue.isEmpty()

    /**
     * The next frame to send, or `null` if there is nothing to send now. The
     * caller must send what it gets; if the channel is busy, keep the frame
     * and send it later. Throws [SourceChangedException] when a file changed;
     * the `cancel` frame comes out of the next call.
     */
    fun nextFrame(): ByteArray? {
        if (queue.isNotEmpty()) {
            val frame = queue.removeAt(queue.size - 1)
            if (queue.isEmpty() && stage == Stage.Offering) stage = Stage.AwaitingDecision
            return frame
        }
        return when (val s = stage) {
            Stage.Offering, Stage.AwaitingDecision, Stage.AwaitingDone, Stage.Over -> null
            Stage.Begin -> {
                val item = plan.files[next]
                val input = item.open() ?: sourceChanged()
                stage = if (item.size == 0L) {
                    closeQuietly(input)
                    Stage.End
                } else {
                    Stage.Data(input, item.size)
                }
                Frame.control(Control.FileBegin(index()))
            }
            is Stage.Data -> {
                val room = WINDOW_BYTES.toULong().let { if (sent - acked >= it) 0uL else it - (sent - acked) }
                if (room == 0uL) return null
                val want = minOf(s.left.toULong(), room, MAX_DATA_BYTES.toULong()).toInt()
                val buffer = ByteArray(want)
                if (!readFully(s.input, buffer)) {
                    closeQuietly(s.input)
                    sourceChanged()
                }
                s.left -= want
                if (s.left == 0L) {
                    closeQuietly(s.input)
                    stage = Stage.End
                }
                sent += want.toULong()
                Frame.Data(buffer).encode()
            }
            Stage.End -> {
                val frame = Frame.control(Control.FileEnd(index()))
                next++
                stage = if (next == plan.files.size) Stage.AwaitingDone else Stage.Begin
                frame
            }
        }
    }

    /** One message arrived from the receiver. */
    fun onFrame(message: ByteArray): SenderEvent {
        if (stage == Stage.Over) return SenderEvent.CloseChannel
        val frame = try {
            Frame.decode(message)
        } catch (_: FrameException) {
            return stop(SenderEvent.CloseChannel)
        }
        // A receiver never sends file data.
        val control = (frame as? Frame.ControlFrame)?.control ?: return stop(SenderEvent.CloseChannel)
        return when {
            control == Control.Accept && stage == Stage.AwaitingDecision -> {
                stage = Stage.Begin
                SenderEvent.Accepted
            }
            control == Control.Decline && stage == Stage.AwaitingDecision -> stop(SenderEvent.Declined)
            // The count only goes up, and never past what was sent.
            control is Control.Ack && control.bytes >= acked && control.bytes <= sent -> {
                acked = control.bytes
                SenderEvent.Nothing
            }
            // Files are confirmed in order, and only once they were sent.
            control is Control.FileOk && control.index.toLong() == confirmed.toLong() && confirmed < next -> {
                confirmed++
                SenderEvent.Nothing
            }
            control == Control.Done && stage == Stage.AwaitingDone && confirmed == plan.files.size && acked == sent ->
                stop(SenderEvent.Done)
            control == Control.Cancel -> stop(SenderEvent.Cancelled)
            control is Control.Fail -> stop(SenderEvent.Failed(control.reason))
            // In the wrong order, or something only a sender sends.
            else -> stop(SenderEvent.CloseChannel)
        }
    }

    /** The person here pressed Cancel. The next frame is `cancel`, and then nothing. */
    fun cancel() {
        if (stage == Stage.Over) return
        (stage as? Stage.Data)?.let { closeQuietly(it.input) }
        stage = Stage.Over
        queue.clear()
        queue.add(Frame.control(Control.Cancel))
    }

    private fun stop(event: SenderEvent): SenderEvent {
        (stage as? Stage.Data)?.let { closeQuietly(it.input) }
        stage = Stage.Over
        queue.clear()
        return event
    }

    private fun sourceChanged(): Nothing {
        cancel()
        throw SourceChangedException()
    }

    // An offer is far smaller than u32::MAX files.
    private fun index(): UInt = next.toUInt()

    override fun toString() = "Sender { .. }"
}

/** Fills [buffer], or false at an early end or a read error (Rust's `read_exact`). */
private fun readFully(input: InputStream, buffer: ByteArray): Boolean {
    var at = 0
    try {
        while (at < buffer.size) {
            val read = input.read(buffer, at, buffer.size - at)
            if (read < 0) return false
            at += read
        }
    } catch (_: IOException) {
        return false
    }
    return true
}

private fun closeQuietly(input: InputStream) {
    try {
        input.close()
    } catch (_: IOException) {
        // Reading is over either way.
    }
}

/** The offer as frames: as many `offer_part`s as it takes, each as full as one frame allows, then `offer_end`. */
private fun offerFrames(plan: SendPlan): List<ByteArray> {
    val frames = ArrayList<ByteArray>()
    var part = ArrayList<FileEntry>()
    var seq = 0u
    fun encode(seq: UInt, files: List<FileEntry>): ByteArray? = try {
        Frame.control(Control.OfferPart(FRAME_VERSION, seq, files))
    } catch (_: FrameException) {
        null
    }
    for (item in plan.files) {
        part.add(FileEntry(item.path, item.size.toULong(), item.digest))
        if (encode(seq, part) == null) {
            // One entry too many for a frame: send the part without it.
            val last = part.removeAt(part.size - 1)
            encode(seq, part)?.let {
                frames.add(it)
                seq++
            }
            part = arrayListOf(last)
        }
    }
    encode(seq, part)?.let(frames::add)
    frames.add(Frame.control(Control.OfferEnd(plan.files.size.toUInt(), plan.totalBytes)))
    return frames
}
