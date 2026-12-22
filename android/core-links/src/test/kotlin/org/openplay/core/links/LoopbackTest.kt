package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.links.clipboard.CLIPBOARD_CHANNEL_LABEL
import org.openplay.core.links.clipboard.ClipboardChannel
import org.openplay.core.links.clipboard.ClipboardItem
import org.openplay.core.links.clipboard.ClipboardLink
import org.openplay.core.links.clipboard.ClipboardMode
import org.openplay.core.links.clipboard.Refused
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.files.FILES_CHANNEL_LABEL
import org.openplay.core.links.files.FilesReceiveChannel
import org.openplay.core.links.files.FilesSendChannel
import org.openplay.core.links.files.QuickSend
import org.openplay.core.links.files.Receiver
import org.openplay.core.links.files.ReceiverEvent
import org.openplay.core.links.files.SendPlan
import org.openplay.core.links.files.Sender
import org.openplay.core.links.files.SenderEvent
import java.nio.file.Files
import java.nio.file.Path

/**
 * A Kotlin sender and a Kotlin receiver through the [DataChannel] interface,
 * over an in-memory channel: what the app does once its WebRTC library gives
 * it a `clipboard` or a `files` channel.
 */
class LoopbackTest {
    @TempDir
    lateinit var source: Path

    @TempDir
    lateinit var target: Path

    @Test
    fun text_goes_from_the_phone_to_the_pc_and_back() {
        val pair = MemoryChannelPair(CLIPBOARD_CHANNEL_LABEL)
        val clock = FakeClock(1_000)
        val phoneGrants = FakeGrants("pc" to LinkAbility.CLIPBOARD)
        val pcGrants = FakeGrants("phone" to LinkAbility.CLIPBOARD)
        val onPhone = ArrayList<String>()
        val onPc = ArrayList<String>()
        val phone = ClipboardChannel(pair.a, ClipboardLink("pc", ClipboardMode.ON_DEMAND), phoneGrants, clock, { onPhone.add(it) })
        val pc = ClipboardChannel(pair.b, ClipboardLink("phone", ClipboardMode.AUTO), pcGrants, clock, { onPc.add(it) })
        phone.attach()
        pc.attach()

        val long = "ünï 🙂 line\n".repeat(3000) // several data frames
        assertNull(phone.sendNow(ClipboardItem.text(long)))
        pair.pump()
        assertEquals(listOf(long), onPc)

        // The PC writes it to its clipboard; that copy is not sent back.
        assertEquals(Refused.ECHO, pc.localCopy(ClipboardItem.text(long)))
        clock.now += 1
        assertNull(pc.localCopy(ClipboardItem.text("from the pc")))
        pair.pump()
        assertEquals(listOf("from the pc"), onPhone)

        // On demand: a copy on the phone is not sent by itself.
        assertEquals(Refused.WAITING_FOR_REQUEST, phone.localCopy(ClipboardItem.text("not sent")))
        // A secret never leaves.
        val secret = ClipboardItem("text/plain", "hunter2".toByteArray(), org.openplay.core.links.clipboard.SourceHints(concealed = true))
        assertEquals(Refused.SENSITIVE, phone.sendNow(secret))
        // Stop on the PC: the next item arrives and is refused.
        pcGrants.stop("phone", LinkAbility.CLIPBOARD)
        assertNull(phone.sendNow(ClipboardItem.text("after stop")))
        pair.pump()
        assertEquals(listOf(long), onPc)
        assertNull(pc.ended)
    }

    @Test
    fun a_file_and_a_folder_go_from_the_phone_to_the_pc() {
        val big = ByteArray(200_000) { (it * 7 + it / 300).toByte() }
        Files.write(source.resolve("photo.jpg"), big)
        Files.createDirectories(source.resolve("Notes/2026"))
        Files.write(source.resolve("Notes/2026/a.txt"), "hello".toByteArray())

        val pair = MemoryChannelPair(FILES_CHANNEL_LABEL)
        val clock = FakeClock(5_000)
        val grants = FakeGrants("phone" to LinkAbility.FILES)
        val senderEvents = ArrayList<SenderEvent>()
        val receiverEvents = ArrayList<ReceiverEvent>()
        val plan = SendPlan.fromPaths(listOf(source.resolve("photo.jpg"), source.resolve("Notes")))
        val phone = FilesSendChannel(pair.a, Sender(plan)) { senderEvents.add(it) }
        val pc = FilesReceiveChannel(pair.b, Receiver(DirectorySink(target), "phone", "Phone"), QuickSend(), grants, clock) { e ->
            receiverEvents.add(e)
        }
        phone.attach()
        pc.attach()

        assertEquals(Flush.SENT, phone.start())
        pair.pump()
        val offer = receiverEvents.filterIsInstance<ReceiverEvent.Offer>().single().offer
        assertEquals("Phone (name chosen by the sender) wants to send you 2 files (200005 bytes)", offer.text)
        assertEquals(listOf("photo.jpg" to 200_000uL, "Notes/2026/a.txt" to 5uL), offer.files)
        assertTrue(Files.list(target).use { it.count() } == 0L, "nothing is written before a person accepts")

        // The person taps Allow; the rest runs by itself through the channel.
        pc.decide(true)
        pair.pump()
        assertEquals(listOf(SenderEvent.Accepted, SenderEvent.Done), senderEvents.filter { it != SenderEvent.Nothing })
        assertEquals(ReceiverEvent.Done(2), receiverEvents.last())
        assertTrue(phone.isOver)
        assertArrayEquals(big, Files.readAllBytes(target.resolve("photo.jpg")))
        assertArrayEquals("hello".toByteArray(), Files.readAllBytes(target.resolve("Notes/2026/a.txt")))
        assertFalse(pair.a.closed || pair.b.closed)
    }

    @Test
    fun a_stalled_sender_is_failed_by_the_receivers_clock() {
        Files.write(source.resolve("a.bin"), ByteArray(100_000) { 1 })
        val pair = MemoryChannelPair(FILES_CHANNEL_LABEL)
        val clock = FakeClock(0)
        val events = ArrayList<SenderEvent>()
        val phone = FilesSendChannel(pair.a, Sender(SendPlan.fromPaths(listOf(source.resolve("a.bin"))))) { events.add(it) }
        val pc = FilesReceiveChannel(pair.b, Receiver(DirectorySink(target), "phone", "Phone"), QuickSend(), FakeGrants("phone" to LinkAbility.FILES), clock)
        phone.attach()
        pc.attach()
        phone.start()
        pair.pump()
        // Allowed, but the phone's frames never arrive: deliver nothing more.
        pc.decide(true)
        pair.b.setOnMessage(null)
        pair.pump()
        clock.now = 59_999
        assertEquals(ReceiverEvent.Nothing, pc.tick())
        clock.now = 60_000
        assertEquals(ReceiverEvent.Failed(org.openplay.core.links.files.FailCode.STALLED), pc.tick())
        pair.pump()
        assertEquals(SenderEvent.Failed(org.openplay.core.links.files.FailCode.STALLED), events.last())
        assertTrue(Files.list(target).use { it.count() } == 0L, "the half file is gone")
    }
}
