package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.openplay.core.links.files.Control
import org.openplay.core.links.files.Decision
import org.openplay.core.links.files.FRAME_VERSION
import org.openplay.core.links.files.FailCode
import org.openplay.core.links.files.FailReason
import org.openplay.core.links.files.FileEntry
import org.openplay.core.links.files.FileOffer
import org.openplay.core.links.files.Frame
import org.openplay.core.links.files.FrameError
import org.openplay.core.links.files.FrameException
import org.openplay.core.links.files.Limits
import org.openplay.core.links.files.MAX_DATA_BYTES
import org.openplay.core.links.files.MAX_FRAME_BYTES
import org.openplay.core.links.files.MAX_NAME_BYTES
import org.openplay.core.links.files.NameError
import org.openplay.core.links.files.OfferError
import org.openplay.core.links.files.OfferResult
import org.openplay.core.links.files.QuickSend
import org.openplay.core.links.files.ReceiveError
import org.openplay.core.links.files.SanitizedName
import org.openplay.core.links.files.Step
import org.openplay.core.links.files.TransferId
import org.openplay.core.links.files.TransferState
import org.openplay.core.links.files.sanitizeFileName
import java.security.MessageDigest

/** The unit tests of quick_send/frame.rs, name.rs and transfer.rs, ported. */
class FilesUnitTest {
    private fun entry(path: List<String>, size: Long, fill: Int) = FileEntry(path, size.toULong(), ByteArray(32) { fill.toByte() })
    private fun decode(raw: ByteArray) = Frame.decode(raw)
    private fun err(raw: ByteArray) = assertThrows<FrameException> { Frame.decode(raw) }.error
    private fun bytes(s: String) = s.toByteArray(Charsets.ISO_8859_1)

    // ── frame.rs ──

    @Test
    fun every_control_message_survives_a_round_trip() {
        val all = listOf(
            Control.OfferPart(FRAME_VERSION, 0u, listOf(entry(listOf("a.txt"), 5, 0xab), entry(listOf("Photos", "2026", "b.jpg"), 0, 0))),
            Control.OfferEnd(2u, 5uL), Control.Accept, Control.Decline, Control.FileBegin(0u), Control.FileEnd(0u),
            Control.Ack(ULong.MAX_VALUE), Control.FileOk(1u), Control.Done, Control.Cancel, Control.Fail(FailCode.BAD_CHECKSUM),
        )
        for (c in all) {
            val b = Frame.control(c)
            assertEquals(1.toByte(), b[0])
            assertEquals(Frame.ControlFrame(c), decode(b))
        }
    }

    @Test
    fun control_messages_have_a_fixed_wire_shape() {
        fun json(c: Control) = String(Frame.control(c), 1, Frame.control(c).size - 1)
        assertEquals("""{"t":"accept"}""", json(Control.Accept))
        assertEquals("""{"t":"file_begin","index":3}""", json(Control.FileBegin(3u)))
        assertEquals("""{"t":"ack","bytes":4096}""", json(Control.Ack(4096uL)))
        assertEquals("""{"t":"fail","reason":"bad_checksum"}""", json(Control.Fail(FailCode.BAD_CHECKSUM)))
        assertEquals("""{"t":"offer_end","count":1,"total":5}""", json(Control.OfferEnd(1u, 5uL)))
        val d = "ab".repeat(32)
        assertEquals(
            """{"t":"offer_part","v":1,"seq":0,"files":[{"path":["Photos","a.jpg"],"size":5,"sha256":"$d"}]}""",
            json(Control.OfferPart(1u, 0u, listOf(entry(listOf("Photos", "a.jpg"), 5, 0xab)))),
        )
    }

    @Test
    fun data_frames_carry_bytes_unchanged_up_to_the_limit() {
        val all = ByteArray(256) { it.toByte() }
        val enc = Frame.Data(all).encode()
        assertEquals(2.toByte(), enc[0])
        assertEquals(Frame.Data(all), decode(enc))
        val most = ByteArray(MAX_DATA_BYTES) { 7 }
        assertEquals(MAX_FRAME_BYTES, Frame.Data(most).encode().size)
        assertEquals(FrameError.TOO_LONG, assertThrows<FrameException> { Frame.Data(ByteArray(MAX_DATA_BYTES + 1)).encode() }.error)
        assertEquals(FrameError.TOO_LONG, err(byteArrayOf(2) + ByteArray(MAX_DATA_BYTES + 1)))
        val tooBig = Control.OfferPart(FRAME_VERSION, 0u, (0 until 400).map { entry(listOf("file-$it.bin"), 1, 1) })
        assertEquals(FrameError.TOO_LONG, assertThrows<FrameException> { Frame.control(tooBig) }.error)
    }

    @Test
    fun frames_that_cannot_be_read_are_errors() {
        val cases = listOf(
            "" to FrameError.EMPTY, "\u0000{}" to FrameError.UNKNOWN_TYPE, "\u0003abc" to FrameError.UNKNOWN_TYPE,
            "\u00ffabc" to FrameError.UNKNOWN_TYPE, "\u0002" to FrameError.EMPTY_DATA, "\u0001" to FrameError.BAD_CONTROL,
            "\u0001not json" to FrameError.BAD_CONTROL, "\u0001{}" to FrameError.BAD_CONTROL,
            "\u0001{\"t\":\"reboot\"}" to FrameError.BAD_CONTROL, "\u0001{\"t\":\"file_begin\"}" to FrameError.BAD_CONTROL,
            "\u0001{\"t\":\"file_begin\",\"index\":-1}" to FrameError.BAD_CONTROL, "\u0001\u00ff\u00fe" to FrameError.BAD_CONTROL,
            "\u0001{\"t\":\"offer_part\",\"v\":2,\"seq\":0,\"files\":[]}" to FrameError.VERSION,
        )
        for ((raw, e) in cases) assertEquals(e, err(bytes(raw)), raw)
    }

    @Test
    fun a_checksum_must_be_exactly_64_lowercase_hex_digits() {
        fun part(d: String) = "\u0001{\"t\":\"offer_part\",\"v\":1,\"seq\":0,\"files\":[{\"path\":[\"a\"],\"size\":1,\"sha256\":\"$d\"}]}"
        decode(bytes(part("0f".repeat(32))))
        for (bad in listOf("0f".repeat(31), "0f".repeat(33), "0F".repeat(32), "zz".repeat(32), "")) {
            assertEquals(FrameError.BAD_CONTROL, err(bytes(part(bad))), bad)
        }
    }

    @Test
    fun a_fail_reason_from_a_newer_receiver_is_still_read() {
        assertEquals(Frame.ControlFrame(Control.Fail(FailCode.OTHER)), decode(bytes("\u0001{\"t\":\"fail\",\"reason\":\"quota\"}")))
    }

    @Test
    fun nothing_from_the_sender_shows_in_to_string_or_errors() {
        val offer = Control.OfferPart(FRAME_VERSION, 0u, listOf(entry(listOf("secret-plans.txt"), 5, 0xab)))
        val shown = "${Frame.ControlFrame(offer)} $offer ${entry(listOf("secret-plans.txt"), 5, 0xab)} ${Frame.Data("secret bytes".toByteArray())}"
        assertFalse(shown.contains("secret"), shown)
        assertTrue(shown.contains("Data(12 bytes)"), shown)
        assertTrue(shown.contains("offer_part"), shown)
        val e = assertThrows<FrameException> { decode(bytes("\u0001{\"t\":\"secret-name\"}")) }
        assertFalse("${e.message} $e".contains("secret"))
    }

    // ── name.rs ──

    private fun name(raw: String) = sanitizeFileName(raw)
    private fun refused(e: NameError) = SanitizedName.Refused(e)

    @Test
    fun hostile_names_are_refused() {
        for (bad in listOf(
            "../../etc/passwd", "/etc/passwd", "C:\\x", "C:x", "a\\b", "a/b", "..", ".", "...", "a\u0000b", "a\nb",
            "a\u202etxt.exe", "", "   ", "CON", "con.txt", "Nul", "COM1", "lpt9.log", "COM\u00b9", "CONIN$", "a:stream", "a<b", "a?b",
        )) {
            assertTrue(name(bad) is SanitizedName.Refused, bad)
        }
        assertEquals(refused(NameError.PATH_LIKE), name(".."))
        assertEquals(refused(NameError.PATH_LIKE), name("../../etc/passwd"))
        assertEquals(refused(NameError.HIDDEN_CHARACTER), name("a\u0000b"))
        assertEquals(refused(NameError.RESERVED), name("CON"))
        assertEquals(refused(NameError.EMPTY), name(""))
        // A lone surrogate cannot come from the wire; one made locally is refused.
        assertEquals(refused(NameError.HIDDEN_CHARACTER), name("a\ud800b"))
    }

    @Test
    fun our_own_temporary_names_cannot_be_claimed_and_long_names_are_refused() {
        assertTrue(name(".openplay-1-0.part") is SanitizedName.Refused)
        assertTrue(name("  .OpenPlay-7-2.part") is SanitizedName.Refused)
        assertEquals(SanitizedName.Ok(".openplay"), name(".openplay"))
        assertEquals(refused(NameError.TOO_LONG), name("a".repeat(MAX_NAME_BYTES + 1)))
        assertEquals(refused(NameError.TOO_LONG), name("a".repeat(1_000_000)))
        assertTrue(name("a".repeat(MAX_NAME_BYTES)) is SanitizedName.Ok)
        assertEquals(refused(NameError.TOO_LONG), name("é".repeat(MAX_NAME_BYTES / 2 + 1)), "bytes, not characters")
    }

    @Test
    fun plain_names_pass_and_harmless_ends_are_trimmed() {
        for ((raw, kept) in listOf(
            "photo.jpg" to "photo.jpg", "my file (2).txt" to "my file (2).txt", ".bashrc" to ".bashrc",
            "日本語.txt" to "日本語.txt", "  a.txt. . " to "a.txt", "console.txt" to "console.txt", "COM10" to "COM10",
        )) {
            assertEquals(SanitizedName.Ok(kept), name(raw))
        }
        val e = NameError.PATH_LIKE.message
        assertFalse(e.contains("etc"))
    }

    // ── transfer.rs ──

    private val g = FakeGrants("dev" to LinkAbility.FILES)
    private fun sha(d: ByteArray) = MessageDigest.getInstance("SHA-256").digest(d)
    private fun file(name: String, data: ByteArray) = FileOffer(emptyList(), name, data.size.toULong(), sha(data))
    private fun fileIn(dir: List<String>, name: String, data: ByteArray) = FileOffer(dir, name, data.size.toULong(), sha(data))
    private fun offer(qs: QuickSend, files: List<FileOffer>, grants: LinkGrants = g, now: Long = 0, display: String = "Laptop") =
        qs.offer(grants, "dev", display, files, now)
    private fun ok(r: OfferResult) = (r as OfferResult.Ok).offer
    private fun err(r: OfferResult) = (r as OfferResult.Err).error
    private fun offerOne(qs: QuickSend, data: ByteArray, now: Long = 0) = ok(offer(qs, listOf(file("a.txt", data)), now = now))

    @Test
    fun happy_path_then_the_slot_is_free() {
        val qs = QuickSend()
        val o = offerOne(qs, "hello world".toByteArray())
        assertEquals(TransferState.Offered, qs.state(o.id))
        assertEquals(Decision.ACCEPTED, qs.decide(g, o.id, true, 0))
        val f = (qs.beginFile(o.id, 0) as Step.Ok).value
        assertEquals(Triple(0, "a.txt", 11uL), Triple(f.index, f.name, f.size))
        assertNull(qs.chunk(o.id, "hello ".toByteArray(), 0))
        assertNull(qs.chunk(o.id, "world".toByteArray(), 0))
        assertTrue((qs.endFile(o.id) as Step.Ok).value.transferDone)
        assertEquals(TransferState.Verified, qs.state(o.id))
        assertFalse(qs.isBusy)
    }

    @Test
    fun bad_checksum_overrun_and_short_fail() {
        val qs = QuickSend()
        var o = ok(offer(qs, listOf(file("a.txt", "good data".toByteArray()))))
        qs.decide(g, o.id, true, 0); qs.beginFile(o.id, 0)
        qs.chunk(o.id, "evil data".toByteArray(), 0)
        assertEquals(Step.Err(ReceiveError.Failed(FailReason.BAD_CHECKSUM)), qs.endFile(o.id))
        assertEquals(TransferState.Failed(FailReason.BAD_CHECKSUM), qs.state(o.id))

        o = offerOne(qs, "12345".toByteArray())
        qs.decide(g, o.id, true, 0); qs.beginFile(o.id, 0)
        assertNull(qs.chunk(o.id, "123".toByteArray(), 0))
        assertEquals(ReceiveError.Failed(FailReason.OVERRUN), qs.chunk(o.id, "456".toByteArray(), 0))
        assertFalse(qs.isBusy)
        assertEquals(ReceiveError.Stale, qs.chunk(o.id, "x".toByteArray(), 0))

        o = offerOne(qs, "12345".toByteArray())
        qs.decide(g, o.id, true, 0); qs.beginFile(o.id, 0)
        qs.chunk(o.id, "123".toByteArray(), 0)
        assertEquals(Step.Err(ReceiveError.Failed(FailReason.SHORT)), qs.endFile(o.id))
    }

    @Test
    fun decline_data_before_allow_and_busy() {
        val qs = QuickSend()
        var o = offerOne(qs, "x".toByteArray())
        assertEquals(Step.Err(ReceiveError.WrongState), qs.beginFile(o.id, 0))
        assertEquals(ReceiveError.WrongState, qs.chunk(o.id, "x".toByteArray(), 0))
        assertEquals(Step.Err(ReceiveError.WrongState), qs.endFile(o.id))
        assertEquals(OfferError.Busy, err(offer(qs, listOf(file("b", "y".toByteArray())))))
        assertEquals(Decision.DECLINED, qs.decide(g, o.id, false, 0))
        assertEquals(TransferState.Declined, qs.state(o.id))
        assertEquals(Decision.STALE, qs.decide(g, o.id, true, 0), "a second answer is stale, not an accept")
        assertFalse(qs.isBusy)
        o = offerOne(qs, "x".toByteArray())
        qs.decide(g, o.id, true, 0)
        qs.beginFile(o.id, 0)
        assertEquals(OfferError.Busy, err(offer(qs, listOf(file("b", "y".toByteArray())))))
    }

    @Test
    fun no_auto_accept_after_a_clock_jump_and_stall_fails() {
        val qs = QuickSend()
        val o = offerOne(qs, "x".toByteArray(), now = 1_000)
        for (t in listOf(-1L /* u64::MAX */, 0L, 10_000_000_000L, 5L)) {
            assertNull(qs.tick(t))
            assertEquals(TransferState.Offered, qs.state(o.id))
        }
        assertEquals(Decision.ACCEPTED, qs.decide(g, o.id, true, 1_000))
        qs.beginFile(o.id, 1_000)
        assertNull(qs.tick(0), "a backwards clock does nothing")
        assertEquals(FailReason.STALLED, qs.tick(61_000))
        assertFalse(qs.isBusy)

        // Empty chunks are not progress; a silent accepted sender cannot hold the slot.
        val q2 = QuickSend()
        val o2 = offerOne(q2, "abc".toByteArray(), now = 1_000)
        q2.decide(g, o2.id, true, 1_000); q2.beginFile(o2.id, 1_000)
        for (step in 1..3) q2.chunk(o2.id, ByteArray(0), 1_000L + step * 30_000)
        assertEquals(FailReason.STALLED, q2.tick(91_000))
        val q3 = QuickSend()
        val o3 = offerOne(q3, "abc".toByteArray(), now = 5_000)
        q3.decide(g, o3.id, true, 5_000)
        assertNull(q3.tick(5_000 + 59_999))
        assertEquals(FailReason.STALLED, q3.tick(5_000 + 60_000))
    }

    @Test
    fun a_grant_is_needed_and_stop_wins_over_allow() {
        val qs = QuickSend()
        assertEquals(OfferError.NotGranted, err(offer(qs, listOf(file("a", "x".toByteArray())), grants = FakeGrants())))
        val grants = FakeGrants("dev" to LinkAbility.FILES)
        val o = ok(offer(qs, listOf(file("a", "x".toByteArray())), grants = grants))
        grants.stop("dev", LinkAbility.FILES)
        assertEquals(Decision.DECLINED, qs.decide(grants, o.id, true, 0))
        assertFalse(qs.isBusy)
        assertEquals(OfferError.InvalidName, err(offer(qs, listOf(file("a", "x".toByteArray())), display = "Evil\u202e")))
    }

    @Test
    fun limits_and_bad_names_are_enforced_before_anyone_is_asked() {
        val qs = QuickSend(Limits(maxFiles = 2, maxTotalBytes = 10uL))
        assertEquals(OfferError.NoFiles, err(offer(qs, emptyList())))
        val one = "1".toByteArray()
        assertEquals(OfferError.TooManyFiles, err(offer(qs, listOf(file("a", one), file("b", one), file("c", one)))))
        assertEquals(OfferError.TooBig, err(offer(qs, listOf(file("a", ByteArray(11))))))
        val huge = { n: String -> FileOffer(emptyList(), n, ULong.MAX_VALUE, ByteArray(32)) }
        assertEquals(OfferError.TooBig, err(offer(qs, listOf(huge("a"), huge("b")))))
        for (bad in listOf("../../etc/passwd", "/etc/passwd", "C:\\x", "a\u0000b", "CON")) {
            assertTrue(err(offer(qs, listOf(file(bad, "x".toByteArray())))) is OfferError.FileName, bad)
        }
        assertEquals(OfferError.FileName(NameError.TOO_LONG), err(offer(qs, listOf(file("a".repeat(5000), "x".toByteArray())))))
        assertTrue(offer(QuickSend(Limits(maxNameBytes = 3)), listOf(file("abcd", "x".toByteArray()))) is OfferResult.Err)
        assertFalse(qs.isBusy)
        assertTrue(offer(qs, listOf(file("a", one), file("b", one))) is OfferResult.Ok)
    }

    @Test
    fun folders_depth_and_path_length() {
        val qs = QuickSend()
        val o = ok(offer(qs, listOf(file("top.txt", "1".toByteArray()), fileIn(listOf("Photos", "2026"), "a.jpg", "22".toByteArray()))))
        assertEquals(listOf("top.txt" to 1uL, "Photos/2026/a.jpg" to 2uL), o.files)
        qs.decide(g, o.id, true, 0)
        assertTrue((qs.beginFile(o.id, 0) as Step.Ok).value.dir.isEmpty())
        qs.chunk(o.id, "1".toByteArray(), 0); qs.endFile(o.id)
        val second = (qs.beginFile(o.id, 0) as Step.Ok).value
        assertEquals(listOf("Photos", "2026"), second.dir)

        for (bad in listOf("..", ".", "", "a/b", "a\\b", "C:", "con", "nul.txt", "evil\u202e", "x\u0000y", "a".repeat(MAX_NAME_BYTES + 1))) {
            val q = QuickSend()
            val r = offer(q, listOf(file("ok.txt", "1".toByteArray()), fileIn(listOf("Photos", bad), "a.jpg", "2".toByteArray())))
            assertTrue((r as? OfferResult.Err)?.error is OfferError.FileName, bad)
            assertFalse(q.isBusy)
        }
        val d = Limits()
        val folders = (0 until d.maxDepth).map { "d$it" }
        assertTrue(offer(QuickSend(), listOf(fileIn(folders.take(d.maxDepth - 1), "f", "1".toByteArray()))) is OfferResult.Ok)
        assertEquals(OfferError.TooDeep, err(offer(QuickSend(), listOf(fileIn(folders, "f", "1".toByteArray())))))
        val long = "n".repeat(MAX_NAME_BYTES)
        assertEquals(OfferError.PathTooLong, err(offer(QuickSend(), listOf(fileIn(List(6) { long }, "f.txt", "1".toByteArray())))))
        assertTrue(offer(QuickSend(), listOf(fileIn(List(5) { long }, "f.txt", "1".toByteArray()))) is OfferResult.Ok)
    }

    @Test
    fun cancel_and_end_session_end_only_their_own_and_names_stay_out_of_to_string() {
        val qs = QuickSend()
        val o = ok(offer(qs, listOf(file("secret-name.txt", "x".toByteArray()))))
        assertFalse("$o $qs ${file("secret-name.txt", "x".toByteArray())}".contains("secret"))
        assertFalse(qs.cancel(TransferId(999)))
        assertFalse(qs.endSession("someone else"))
        assertTrue(qs.endSession("dev"))
        assertEquals(TransferState.Declined, qs.state(o.id))
        val o2 = offerOne(qs, "x".toByteArray())
        qs.decide(g, o2.id, true, 0)
        val started = (qs.beginFile(o2.id, 0) as Step.Ok).value
        assertFalse(started.toString().contains("a.txt"))
        assertTrue(qs.cancel(o2.id))
        assertEquals(TransferState.Failed(FailReason.CANCELLED), qs.state(o2.id))
    }
}
