package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.clipboard.Arrived
import org.openplay.core.links.clipboard.CLIPBOARD_MAX_DATA_BYTES
import org.openplay.core.links.clipboard.CLIPBOARD_MAX_FRAME_BYTES
import org.openplay.core.links.clipboard.ClipboardChannel
import org.openplay.core.links.clipboard.ClipboardEnded
import org.openplay.core.links.clipboard.ClipboardItem
import org.openplay.core.links.clipboard.ClipboardLink
import org.openplay.core.links.clipboard.ClipboardMode
import org.openplay.core.links.clipboard.ECHO_MEMORY
import org.openplay.core.links.clipboard.MAX_BAD_ITEMS_IN_A_ROW
import org.openplay.core.links.clipboard.MAX_CLIPBOARD_BYTES
import org.openplay.core.links.clipboard.MAX_REFUSALS_IN_A_ROW
import org.openplay.core.links.clipboard.Outgoing
import org.openplay.core.links.clipboard.RATE_MAX_ITEMS
import org.openplay.core.links.clipboard.RATE_WINDOW_MS
import org.openplay.core.links.clipboard.Refused
import org.openplay.core.links.clipboard.SendFrames
import org.openplay.core.links.clipboard.SharedClipboard
import org.openplay.core.links.clipboard.SourceHints

/** The unit tests of clipboard.rs and clipboard/link.rs, ported, and the channel's limits. */
class ClipboardTest {
    private val dev = "dev-1"
    private fun granted() = FakeGrants(dev to LinkAbility.CLIPBOARD)
    private fun auto() = SharedClipboard().also { it.mode = ClipboardMode.AUTO }
    private fun refused(why: Refused) = Outgoing.Refusal(why)
    private fun text(o: Outgoing) = (o as Outgoing.Text).text

    // ── clipboard.rs ──

    @Test
    fun off_by_default_sends_and_accepts_nothing() {
        val g = granted()
        val c = SharedClipboard()
        assertEquals(ClipboardMode.OFF, c.mode)
        val item = ClipboardItem.text("hello")
        assertEquals(refused(Refused.OFF), c.onLocalCopy(g, dev, item, 0))
        assertEquals(refused(Refused.OFF), c.sendNow(g, dev, item, 0))
        assertEquals(refused(Refused.OFF), c.onReceived(g, dev, "text/plain", "x".toByteArray(), 0))
    }

    @Test
    fun on_demand_sends_nothing_until_asked() {
        val g = granted()
        val c = SharedClipboard().also { it.mode = ClipboardMode.ON_DEMAND }
        val item = ClipboardItem.text("hello")
        assertEquals(refused(Refused.WAITING_FOR_REQUEST), c.onLocalCopy(g, dev, item, 0))
        assertEquals("hello", text(c.sendNow(g, dev, item, 1)))
    }

    @Test
    fun nothing_without_a_grant_and_stop_revokes() {
        val g = granted()
        val c = auto()
        assertTrue(c.onLocalCopy(g, dev, ClipboardItem.text("a"), 0) is Outgoing.Text)
        g.stop(dev, LinkAbility.CLIPBOARD)
        assertEquals(refused(Refused.NOT_ALLOWED), c.onLocalCopy(g, dev, ClipboardItem.text("b"), 1))
        assertEquals(refused(Refused.NOT_ALLOWED), c.onReceived(g, dev, "text/plain", "hi".toByteArray(), 1))
        // A Files grant is not a Clipboard grant.
        assertEquals(
            refused(Refused.NOT_ALLOWED),
            auto().onLocalCopy(FakeGrants(dev to LinkAbility.FILES), dev, ClipboardItem.text("x"), 0),
        )
    }

    @Test
    fun password_manager_copy_is_not_sent_even_when_pressed() {
        val g = granted()
        val hints = SourceHints.fromMimeEntries(
            listOf("text/plain" to "hunter2".toByteArray(), "x-kde-passwordManagerHint" to "secret".toByteArray()),
        )
        assertTrue(hints.kdePasswordManagerSecret)
        val item = ClipboardItem("text/plain;charset=utf-8", "hunter2".toByteArray(), hints)
        val c = auto()
        assertEquals(refused(Refused.SENSITIVE), c.onLocalCopy(g, dev, item, 0))
        c.mode = ClipboardMode.ON_DEMAND
        assertEquals(refused(Refused.SENSITIVE), c.sendNow(g, dev, item, 1))
    }

    @Test
    fun echo_is_not_sent_back_and_memory_is_bounded() {
        val g = granted()
        val c = auto()
        assertEquals("from peer", text(c.onReceived(g, dev, "text/plain;charset=utf-8", "from peer".toByteArray(), 0)))
        assertEquals(refused(Refused.ECHO), c.onLocalCopy(g, dev, ClipboardItem.text("from peer"), 1))
        assertTrue(c.onLocalCopy(g, dev, ClipboardItem.text("mine"), 2) is Outgoing.Text)
        assertEquals(refused(Refused.ECHO), c.onLocalCopy(g, dev, ClipboardItem.text("mine"), 3))

        val d = auto()
        var now = 0L
        for (i in 0 until ECHO_MEMORY + 3) {
            now += RATE_WINDOW_MS
            assertTrue(d.onLocalCopy(g, dev, ClipboardItem.text("t$i"), now) is Outgoing.Text)
        }
        now += RATE_WINDOW_MS
        assertTrue(d.onLocalCopy(g, dev, ClipboardItem.text("t0"), now) is Outgoing.Text, "the oldest was forgotten")
        assertEquals(refused(Refused.ECHO), d.onLocalCopy(g, dev, ClipboardItem.text("t${ECHO_MEMORY + 2}"), now + RATE_WINDOW_MS))
    }

    @Test
    fun oversize_refused_and_exact_limit_accepted() {
        val g = granted()
        val c = auto()
        val big = "a".repeat(MAX_CLIPBOARD_BYTES + 1)
        assertEquals(refused(Refused.TOO_LARGE), c.onLocalCopy(g, dev, ClipboardItem.text(big), 0))
        assertEquals(refused(Refused.TOO_LARGE), c.onReceived(g, dev, "text/plain", big.toByteArray(), 0))
        assertEquals(MAX_CLIPBOARD_BYTES, text(c.onLocalCopy(g, dev, ClipboardItem.text("a".repeat(MAX_CLIPBOARD_BYTES)), 0)).length)
    }

    @Test
    fun control_characters_are_refused_both_ways_but_not_tab_and_line_ends() {
        val g = granted()
        for (bad in listOf('\u0000', '\u0007', '\u0008', '\u000b', '\u000c', '\u001b', '\u001f', '\u007f', '\u0080', '\u009b', '\u009f')) {
            val t = "ls${bad}[31m"
            assertEquals(refused(Refused.CONTROL_CHARACTERS), auto().sendNow(g, dev, ClipboardItem.text(t), 0), "$bad".codePointAt(0).toString())
            assertEquals(refused(Refused.CONTROL_CHARACTERS), auto().onReceived(g, dev, "text/plain", t.toByteArray(), 0))
        }
        val fine = "a\tb\r\nc\u200d\u200f\u00a0"
        assertEquals(fine, text(auto().onReceived(g, dev, "text/plain", fine.toByteArray(), 0)))
        val s = "  line one\r\n\tünï ✓ \u200b\n"
        assertEquals(s, text(auto().onLocalCopy(g, dev, ClipboardItem.text(s), 0)), "passed on unchanged")
    }

    @Test
    fun rate_limit_uses_the_given_clock_both_ways() {
        val g = granted()
        val c = auto()
        for (i in 0 until RATE_MAX_ITEMS) assertTrue(c.onLocalCopy(g, dev, ClipboardItem.text("a$i"), i.toLong()) is Outgoing.Text)
        assertEquals(refused(Refused.RATE_LIMITED), c.onLocalCopy(g, dev, ClipboardItem.text("over"), 100))
        // A refused item does not use up the window or get remembered.
        assertTrue(c.onLocalCopy(g, dev, ClipboardItem.text("over"), RATE_WINDOW_MS + 10) is Outgoing.Text)
        val r = auto()
        for (i in 0 until RATE_MAX_ITEMS) assertTrue(r.onReceived(g, dev, "text/plain", "r$i".toByteArray(), 0) is Outgoing.Text)
        assertEquals(refused(Refused.RATE_LIMITED), r.onReceived(g, dev, "text/plain", "more".toByteArray(), 1))
        // A person may send the same text again, but not past the limit.
        val p = SharedClipboard().also { it.mode = ClipboardMode.ON_DEMAND }
        repeat(RATE_MAX_ITEMS) { assertTrue(p.sendNow(g, dev, ClipboardItem.text("again"), it.toLong()) is Outgoing.Text) }
        assertEquals(refused(Refused.RATE_LIMITED), p.sendNow(g, dev, ClipboardItem.text("again"), 100))
    }

    @Test
    fun end_session_forgets_hashes_keeps_mode() {
        val g = granted()
        val c = auto()
        c.onReceived(g, dev, "text/plain", "x".toByteArray(), 0)
        c.endSession()
        assertEquals(ClipboardMode.AUTO, c.mode)
        assertTrue(c.onLocalCopy(g, dev, ClipboardItem.text("x"), 1) is Outgoing.Text)
    }

    @Test
    fun to_string_never_contains_the_text() {
        val secret = "correct-horse-battery-staple"
        val g = granted()
        val item = ClipboardItem.text(secret)
        val out = auto().onLocalCopy(g, dev, item, 0)
        val link = ClipboardLink(dev, ClipboardMode.AUTO)
        val frames = link.sendNow(g, item, 1)
        val arrived = ClipboardLink(dev, ClipboardMode.AUTO).let { there ->
            (frames as SendFrames.Frames).frames.map { there.onFrame(g, it, 0) }.last()
        }
        assertTrue(arrived is Arrived.Text)
        for (s in listOf(item.toString(), out.toString(), frames.toString(), arrived.toString(), link.toString(), auto().toString())) {
            assertFalse(s.contains("horse"), s)
        }
        assertTrue(out.toString().contains(secret.length.toString()))
    }

    // ── clipboard/link.rs ──

    private fun link(mode: ClipboardMode) = ClipboardLink("dev", mode)
    private val g = FakeGrants("dev" to LinkAbility.CLIPBOARD)
    private fun frames(s: SendFrames) = (s as SendFrames.Frames).frames

    private fun deliver(to: ClipboardLink, grants: LinkGrants, frames: List<ByteArray>, now: Long): Arrived {
        var last: Arrived = Arrived.Nothing
        frames.forEachIndexed { n, f ->
            last = to.onFrame(grants, f, now)
            if (n + 1 < frames.size) assertEquals(Arrived.Nothing, last, "frame $n")
        }
        return last
    }

    private fun start(json: String) = byteArrayOf(1) + json.toByteArray()

    @Test
    fun text_sent_on_request_arrives_whole_whatever_its_size() {
        val texts = listOf("hello", "ünï¢ødé 🙂\nsecond line", "x".repeat(CLIPBOARD_MAX_DATA_BYTES), "y".repeat(CLIPBOARD_MAX_DATA_BYTES + 1), "é".repeat(MAX_CLIPBOARD_BYTES / 2))
        texts.forEachIndexed { n, t ->
            val now = n * 100_000L
            val f = frames(link(ClipboardMode.ON_DEMAND).sendNow(g, ClipboardItem.text(t), now))
            assertTrue(f.size <= 6)
            assertTrue(f.all { it.size <= CLIPBOARD_MAX_FRAME_BYTES })
            assertEquals(Arrived.Text(t).toString(), deliver(link(ClipboardMode.ON_DEMAND), g, f, now).toString())
            assertEquals(t, (deliver(link(ClipboardMode.ON_DEMAND), g, f, now) as Arrived.Text).text)
        }
    }

    @Test
    fun the_wire_shape_is_fixed() {
        val f = ClipboardLink.framesFor("hi")
        assertEquals(2, f.size)
        assertEquals("01" + hex("""{"t":"text","v":1,"bytes":2}""".toByteArray()), hex(f[0]))
        assertEquals("026869", hex(f[1]))
    }

    @Test
    fun anything_that_is_not_the_protocol_closes_the_channel() {
        val alone = listOf(
            byteArrayOf(), byteArrayOf(9, 1, 2), byteArrayOf(2, 'x'.code.toByte()), byteArrayOf(1),
            start("not json"), start("""{"t":"image","v":1,"bytes":4}"""), start("""{"t":"text","v":2,"bytes":4}"""),
            start("""{"t":"text","v":1,"bytes":0}"""), start("""{"t":"text","v":1,"bytes":4,"run":"x"}"""),
            start("""{"t":"text","v":1,"bytes":-1}"""), start("""{"t":"text","v":1,"bytes":${MAX_CLIPBOARD_BYTES + 1}}"""),
            ByteArray(CLIPBOARD_MAX_FRAME_BYTES + 1) { 2 },
        )
        for (f in alone) assertEquals(Arrived.CloseChannel, link(ClipboardMode.AUTO).onFrame(g, f, 0))
        for (bad in listOf(byteArrayOf(2, 97, 98, 99), byteArrayOf(2), start("""{"t":"text","v":1,"bytes":2}"""))) {
            val r = link(ClipboardMode.AUTO)
            assertEquals(Arrived.Nothing, r.onFrame(g, start("""{"t":"text","v":1,"bytes":2}"""), 0))
            assertEquals(Arrived.CloseChannel, r.onFrame(g, bad, 0))
            assertEquals(Arrived.CloseChannel, r.onFrame(g, byteArrayOf(2, 97), 0), "the half item is gone")
        }
    }

    @Test
    fun the_end_of_a_session_drops_a_half_item() {
        val r = link(ClipboardMode.AUTO)
        val f = ClipboardLink.framesFor("z".repeat(CLIPBOARD_MAX_DATA_BYTES + 10))
        assertEquals(Arrived.Nothing, r.onFrame(g, f[0], 0))
        assertEquals(Arrived.Nothing, r.onFrame(g, f[1], 0))
        r.endSession()
        assertEquals(Arrived.CloseChannel, r.onFrame(g, f[2], 0))
        assertEquals(ClipboardMode.AUTO, r.mode)
    }

    // ── The channel's limits (openplay-receiver/src/net/clipboard.rs) ──

    private fun channelFor(pair: MemoryChannelPair, ended: MutableList<ClipboardEnded>, got: MutableList<String>) =
        ClipboardChannel(pair.b, link(ClipboardMode.AUTO), g, FakeClock(), { got.add(it) }, { ended.add(it) }).also { it.attach() }

    @Test
    fun items_no_honest_device_sends_close_the_channel_after_three_in_a_row() {
        val pair = MemoryChannelPair("clipboard")
        val ended = ArrayList<ClipboardEnded>()
        val got = ArrayList<String>()
        val channel = channelFor(pair, ended, got)
        val notUtf8 = listOf(start("""{"t":"text","v":1,"bytes":1}"""), byteArrayOf(2, 0xff.toByte()))
        repeat(MAX_BAD_ITEMS_IN_A_ROW - 1) { notUtf8.forEach { channel.onMessage(it) } }
        // A good item in between starts the count again.
        ClipboardLink.framesFor("ok").forEach { channel.onMessage(it) }
        repeat(MAX_BAD_ITEMS_IN_A_ROW - 1) { notUtf8.forEach { channel.onMessage(it) } }
        assertTrue(ended.isEmpty())
        notUtf8.forEach { channel.onMessage(it) }
        assertEquals(listOf(ClipboardEnded.BROKE_THE_RULES), ended)
        assertTrue(pair.b.closed)
        assertEquals(listOf("ok"), got)
        assertEquals(Arrived.CloseChannel, channel.onMessage(ClipboardLink.framesFor("late")[0]))
    }

    @Test
    fun too_many_refused_items_close_the_channel_and_a_broken_frame_at_once() {
        val pair = MemoryChannelPair("clipboard")
        val ended = ArrayList<ClipboardEnded>()
        val channel = channelFor(pair, ended, ArrayList())
        // Twenty items at the same moment: five pass, the rest are rate limited.
        var n = 0
        while (ended.isEmpty() && n < 100) {
            ClipboardLink.framesFor("item $n").forEach { channel.onMessage(it) }
            n++
        }
        assertEquals(listOf(ClipboardEnded.TOO_MANY_REFUSED), ended)
        assertEquals(RATE_MAX_ITEMS + MAX_REFUSALS_IN_A_ROW, n)

        val other = MemoryChannelPair("clipboard")
        val ended2 = ArrayList<ClipboardEnded>()
        val c2 = channelFor(other, ended2, ArrayList())
        c2.onMessage(byteArrayOf(7))
        assertEquals(listOf(ClipboardEnded.BROKE_THE_RULES), ended2)
        assertTrue(other.b.closed)
    }

    @Test
    fun a_busy_channel_keeps_the_frames_in_order() {
        val pair = MemoryChannelPair("clipboard")
        val got = ArrayList<String>()
        val here = ClipboardChannel(pair.a, link(ClipboardMode.ON_DEMAND), g, FakeClock(), {})
        val there = ClipboardChannel(pair.b, link(ClipboardMode.AUTO), g, FakeClock(), { got.add(it) }).also { it.attach() }
        pair.a.room = 1
        val text = "q".repeat(CLIPBOARD_MAX_DATA_BYTES * 3)
        assertEquals(null, here.sendNow(ClipboardItem.text(text)))
        assertEquals(Flush.BUSY, here.flush())
        while (here.flush() != Flush.SENT) pair.a.room = 1
        pair.pump()
        assertEquals(listOf(text), got)
        assertEquals(null, there.ended)
    }
}
