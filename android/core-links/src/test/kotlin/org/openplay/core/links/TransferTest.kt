package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.links.files.ACK_EVERY_BYTES
import org.openplay.core.links.files.Control
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.files.FRAME_VERSION
import org.openplay.core.links.files.FailCode
import org.openplay.core.links.files.FileEntry
import org.openplay.core.links.files.Frame
import org.openplay.core.links.files.MAX_DATA_BYTES
import org.openplay.core.links.files.MAX_OFFER_BYTES
import org.openplay.core.links.files.PlanError
import org.openplay.core.links.files.PlanException
import org.openplay.core.links.files.QuickSend
import org.openplay.core.links.files.Receiver
import org.openplay.core.links.files.ReceiverEvent
import org.openplay.core.links.files.SendItem
import org.openplay.core.links.files.SendPlan
import org.openplay.core.links.files.Sender
import org.openplay.core.links.files.SenderEvent
import org.openplay.core.links.files.SourceChangedException
import org.openplay.core.links.files.WINDOW_BYTES
import org.openplay.core.links.files.flushReceiver
import org.openplay.core.links.files.pumpSender
import java.nio.file.Files
import java.nio.file.Path

/** Both ends against each other with no network: tests of tests/quick_send_transfer.rs, ported. */
class TransferTest {
    @TempDir
    lateinit var source: Path

    @TempDir
    lateinit var target: Path

    private val grants = FakeGrants("dev" to LinkAbility.FILES)
    private val rules = QuickSend()
    private fun receiver() = Receiver(DirectorySink(target), "dev", "Laptop")
    private fun control(c: Control) = Frame.control(c)
    private fun data(b: ByteArray) = Frame.Data(b).encode()
    private fun decode(f: ByteArray) = (Frame.decode(f) as Frame.ControlFrame).control

    private fun pattern(len: Int, seed: Int) = ByteArray(len) { (((it * 31 + seed) and 0xFF) xor ((it shr 8) and 0xFF)).toByte() }

    private fun write(rel: String, bytes: ByteArray): Path =
        source.resolve(rel).also { Files.createDirectories(it.parent); Files.write(it, bytes) }

    private fun listing(): List<String> {
        val out = ArrayList<String>()
        Files.walk(target).use { s ->
            s.filter { it != target }.forEach { out.add(target.relativize(it).toString() + if (Files.isDirectory(it)) "/" else "") }
        }
        return out.sorted()
    }

    private class Outcome(val sender: MutableList<SenderEvent> = ArrayList(), val receiver: MutableList<ReceiverEvent> = ArrayList(), var mostUnconfirmed: Long = 0)

    private fun run(sender: Sender, receiver: Receiver, allow: Boolean): Outcome {
        val o = Outcome()
        while (true) {
            var moved = false
            while (true) {
                val frame = sender.nextFrame() ?: break
                moved = true
                if (Frame.decode(frame) is Frame.Data) {
                    val sent = receiver.written.toLong() + frame.size - 1
                    o.mostUnconfirmed = maxOf(o.mostUnconfirmed, sent - sender.progress.first.toLong())
                }
                when (val e = receiver.onFrame(rules, grants, frame, 0)) {
                    ReceiverEvent.Nothing -> {}
                    is ReceiverEvent.Offer -> {
                        o.receiver.add(e)
                        val answer = receiver.decide(rules, grants, allow, 0)
                        if (answer != ReceiverEvent.Nothing) o.receiver.add(answer)
                    }
                    else -> o.receiver.add(e)
                }
                for (reply in receiver.takeOutgoing()) {
                    val e = sender.onFrame(reply)
                    if (e != SenderEvent.Nothing) o.sender.add(e)
                }
            }
            if (!moved) return o
        }
    }

    @Test
    fun files_and_a_folder_arrive_intact_and_nothing_of_the_users_is_touched() {
        val big = pattern(300 * 1024 + 17, 7)
        write("notes.txt", "hello".toByteArray())
        write("empty.bin", ByteArray(0))
        write("Photos/x.jpg", big)
        write("Photos/2026/y.jpg", pattern(MAX_DATA_BYTES, 3))
        Files.createDirectories(source.resolve("Photos/nothing-in-here"))
        Files.createDirectory(target.resolve("Photos"))
        Files.write(target.resolve("Photos/mine.jpg"), "mine".toByteArray())
        Files.write(target.resolve("notes.txt"), "my own notes".toByteArray())

        val plan = SendPlan.fromPaths(listOf(source.resolve("notes.txt"), source.resolve("empty.bin"), source.resolve("Photos")))
        assertEquals(4, plan.fileCount)
        val total = plan.totalBytes
        val sender = Sender(plan)
        val receiver = receiver()
        val o = run(sender, receiver, true)
        assertEquals(listOf(SenderEvent.Accepted, SenderEvent.Done), o.sender)
        assertEquals(ReceiverEvent.Done(4), o.receiver.last())
        assertTrue(sender.isOver && receiver.isOver)
        assertEquals(total to total, sender.progress)
        assertFalse(rules.isBusy)
        assertEquals(
            listOf("Photos (1)/", "Photos (1)/2026/", "Photos (1)/2026/y.jpg", "Photos (1)/x.jpg", "Photos/", "Photos/mine.jpg", "empty.bin", "notes (1).txt", "notes.txt"),
            listing(),
        )
        assertArrayEquals("hello".toByteArray(), Files.readAllBytes(target.resolve("notes (1).txt")))
        assertArrayEquals(big, Files.readAllBytes(target.resolve("Photos (1)/x.jpg")))
    }

    @Test
    fun the_sender_never_runs_ahead_of_the_receiver() {
        write("big.bin", pattern((3 * WINDOW_BYTES).toInt(), 1))
        val o = run(Sender(SendPlan.fromPaths(listOf(source.resolve("big.bin")))), receiver(), true)
        assertEquals(SenderEvent.Done, o.sender.last())
        assertTrue(o.mostUnconfirmed <= ACK_EVERY_BYTES + MAX_DATA_BYTES, "${o.mostUnconfirmed}")

        val sender = Sender(SendPlan.fromPaths(listOf(source.resolve("big.bin"))))
        while (sender.nextFrame() != null) Unit
        assertEquals(SenderEvent.Accepted, sender.onFrame(control(Control.Accept)))
        var sent = 0L
        while (true) {
            val f = sender.nextFrame() ?: break
            (Frame.decode(f) as? Frame.Data)?.let { sent += it.size }
        }
        assertEquals(WINDOW_BYTES, sent)
        assertNull(sender.nextFrame(), "it must wait, not send")
        assertEquals(SenderEvent.Nothing, sender.onFrame(control(Control.Ack(1000uL))))
        var more = 0L
        while (true) {
            val f = sender.nextFrame() ?: break
            (Frame.decode(f) as? Frame.Data)?.let { more += it.size }
        }
        assertEquals(1000L, more)
    }

    @Test
    fun a_declined_offer_writes_nothing() {
        write("a.txt", "hello".toByteArray())
        val sender = Sender(SendPlan.fromPaths(listOf(source.resolve("a.txt"))))
        val o = run(sender, receiver(), false)
        assertEquals(listOf(SenderEvent.Declined), o.sender)
        assertTrue(listing().isEmpty())
        assertNull(sender.nextFrame())
    }

    @Test
    fun the_sender_does_not_offer_a_name_the_receiver_would_refuse_and_links_are_not_sent() {
        assertEquals(PlanError.BAD_NAME, assertThrows<PlanException> { SendPlan.fromPaths(listOf(write("a.txt.", "x".toByteArray()))) }.error)
        assertEquals(PlanError.BAD_NAME, assertThrows<PlanException> { SendPlan.fromPaths(listOf(write("CON", "x".toByteArray()))) }.error)
        write("dir/real.txt", "real".toByteArray())
        Files.createSymbolicLink(source.resolve("dir/link.txt"), source.resolve("dir/real.txt"))
        val plan = SendPlan.fromPaths(listOf(source.resolve("dir")))
        assertEquals(1, plan.fileCount)
        assertEquals(1, plan.skipped)
        assertEquals(PlanError.EMPTY, assertThrows<PlanException> { SendPlan.fromPaths(emptyList()) }.error)
        Files.createDirectory(source.resolve("empty-folder"))
        assertEquals(PlanError.EMPTY, assertThrows<PlanException> { SendPlan.fromPaths(listOf(source.resolve("empty-folder"))) }.error)
        assertEquals(PlanError.IO, assertThrows<PlanException> { SendPlan.fromPaths(listOf(source.resolve("missing.txt"))) }.error)
        // A plan built from items keeps the same rule.
        val item = SendItem(listOf("ok", "..."), 0, ByteArray(32)) { null }
        assertEquals(PlanError.BAD_NAME, assertThrows<PlanException> { SendPlan.of(listOf(item)) }.error)
    }

    @Test
    fun a_half_file_left_by_an_earlier_run_does_not_block_a_transfer() {
        val leftover = target.resolve(".openplay-1-0.part")
        Files.write(leftover, "half a file from last time".toByteArray())
        write("a.bin", "abc".toByteArray())
        val o = run(Sender(SendPlan.fromPaths(listOf(source.resolve("a.bin")))), receiver(), true)
        assertEquals(ReceiverEvent.Done(1), o.receiver.last())
        assertArrayEquals("half a file from last time".toByteArray(), Files.readAllBytes(leftover))
    }

    @Test
    fun an_offer_over_512_kib_in_parts_that_are_each_fine_is_refused() {
        val r = receiver()
        var bytes = 0
        var seq = 0u
        val event: ReceiverEvent
        while (true) {
            val f = control(Control.OfferPart(FRAME_VERSION, seq, (0 until 100).map { FileEntry(listOf("f$it.bin"), 2uL, ByteArray(32)) }))
            bytes += f.size
            seq++
            val e = r.onFrame(rules, grants, f, 0)
            if (e == ReceiverEvent.Nothing) assertTrue(bytes <= MAX_OFFER_BYTES) else { event = e; break }
        }
        assertEquals(ReceiverEvent.Failed(FailCode.OFFER), event)
        assertTrue(bytes > MAX_OFFER_BYTES)
    }

    @Test
    fun the_sender_closes_the_channel_on_anything_that_is_not_the_protocol() {
        write("a.bin", pattern(50_000, 2))
        fun fresh() = Sender(SendPlan.fromPaths(listOf(source.resolve("a.bin")))).also { while (it.nextFrame() != null) Unit }
        fun accepted() = fresh().also { it.onFrame(control(Control.Accept)); while (it.nextFrame() != null) Unit }
        for (f in listOf(control(Control.Done), control(Control.FileOk(0u)), control(Control.Ack(1uL)), data("abc".toByteArray()), byteArrayOf(7))) {
            val s = fresh()
            assertEquals(SenderEvent.CloseChannel, s.onFrame(f))
            assertTrue(s.isOver)
        }
        for (f in listOf(control(Control.Ack(50_001uL)), control(Control.FileOk(1u)), control(Control.Done), control(Control.Accept), control(Control.FileBegin(0u)))) {
            val s = accepted()
            assertEquals(SenderEvent.CloseChannel, s.onFrame(f))
            assertNull(s.nextFrame())
        }
        val s = accepted()
        assertEquals(SenderEvent.Nothing, s.onFrame(control(Control.Ack(100uL))))
        assertEquals(SenderEvent.CloseChannel, s.onFrame(control(Control.Ack(99uL))), "an ack may not go backwards")
        val f = fresh()
        assertEquals(SenderEvent.Failed(FailCode.BUSY), f.onFrame(control(Control.Fail(FailCode.BUSY))))
        assertTrue(f.isOver)
    }

    @Test
    fun a_file_that_changed_after_it_was_hashed_is_not_sent_and_the_cancel_still_goes() {
        val path = write("a.bin", pattern(1000, 4))
        val sender = Sender(SendPlan.fromPaths(listOf(path)))
        val channel = MemoryChannelPair("files").a
        val outbox = Outbox()
        assertEquals(Flush.SENT, outbox.pumpSender(sender, channel))
        sender.onFrame(control(Control.Accept))
        channel.sent.clear()
        Files.write(path, "shorter now".toByteArray())
        assertThrows<SourceChangedException> { outbox.pumpSender(sender, channel) }
        assertEquals(listOf(Control.Cancel), channel.sent.map { decode(it) })
        assertTrue(outbox.isEmpty)
    }

    @Test
    fun a_busy_channel_delays_frames_and_never_drops_or_reorders_them() {
        val big = pattern(700_000, 11)
        write("big.bin", big)
        write("small.txt", "small".toByteArray())
        val sender = Sender(SendPlan.fromPaths(listOf(source.resolve("big.bin"), source.resolve("small.txt"))))
        val receiver = receiver()
        val toReceiver = MemoryChannelPair("files")
        val toSender = MemoryChannelPair("files")
        val (senderBox, receiverBox) = Outbox() to Outbox()
        val events = ArrayList<SenderEvent>()
        var busy = 0
        for (round in 0 until 10_000) {
            toReceiver.a.room = round % 3
            toSender.a.room = (round + 1) % 2
            if (senderBox.pumpSender(sender, toReceiver.a) == Flush.BUSY) busy++
            for (f in toReceiver.a.sent.toList().also { toReceiver.a.sent.clear() }) {
                if (receiver.onFrame(rules, grants, f, 0) is ReceiverEvent.Offer) receiver.decide(rules, grants, true, 0)
            }
            if (receiverBox.flushReceiver(receiver, toSender.a) == Flush.BUSY) busy++
            for (f in toSender.a.sent.toList().also { toSender.a.sent.clear() }) events.add(sender.onFrame(f))
            if (sender.isOver && receiver.isOver && receiverBox.isEmpty) break
        }
        assertEquals(SenderEvent.Done, events.last())
        assertFalse(SenderEvent.CloseChannel in events)
        assertTrue(busy > 10)
        assertEquals(listOf("big.bin", "small.txt"), listing())
        assertArrayEquals(big, Files.readAllBytes(target.resolve("big.bin")))
    }

    @Test
    fun a_closed_channel_is_reported_and_the_frame_is_kept() {
        write("a.txt", "hello".toByteArray())
        val sender = Sender(SendPlan.fromPaths(listOf(source.resolve("a.txt"))))
        val channel = MemoryChannelPair("files").a.also { it.closed = true }
        val outbox = Outbox()
        assertEquals(Flush.CLOSED, outbox.pumpSender(sender, channel))
        assertTrue(channel.sent.isEmpty())
        assertFalse(outbox.isEmpty)
        assertFalse(outbox.toString().contains("a.txt"))
    }

    @Test
    fun the_receiver_cancelling_mid_file_removes_the_half_file_and_stops_the_sender() {
        write("a.bin", pattern(100_000, 5))
        val sender = Sender(SendPlan.fromPaths(listOf(source.resolve("a.bin"))))
        val r = receiver()
        while (true) {
            val f = sender.nextFrame() ?: break
            if (r.onFrame(rules, grants, f, 0) is ReceiverEvent.Offer) r.decide(rules, grants, true, 0)
            r.takeOutgoing().forEach { sender.onFrame(it) }
            if (r.written > 20_000uL) break
        }
        assertEquals(1, Files.list(target).use { it.count() }.toInt(), "the half file")
        r.cancel(rules)
        assertTrue(listing().isEmpty(), "the half file is gone")
        val out = r.takeOutgoing()
        assertEquals(Control.Cancel, decode(out.last()))
        assertEquals(SenderEvent.Cancelled, sender.onFrame(out.last()))
        assertFalse(rules.isBusy)
    }

    @Test
    fun nothing_from_the_peer_shows_in_to_string() {
        write("secret-name.txt", "abc".toByteArray())
        val plan = SendPlan.fromPaths(listOf(source.resolve("secret-name.txt")))
        val r = receiver()
        val shown = "$r $plan ${Sender(plan)} ${DirectorySink(target)} ${plan.toString()}"
        assertFalse(shown.contains("secret"), shown)
    }
}
