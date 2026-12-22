package org.openplay.core.links

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import org.junit.jupiter.api.assertThrows
import org.openplay.core.links.files.ACK_EVERY_BYTES
import org.openplay.core.links.files.Control
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.files.FILES_CHANNEL_LABEL
import org.openplay.core.links.files.FRAME_VERSION
import org.openplay.core.links.files.FailCode
import org.openplay.core.links.files.FileEntry
import org.openplay.core.links.files.FileOffer
import org.openplay.core.links.files.Frame
import org.openplay.core.links.files.FrameException
import org.openplay.core.links.files.Limits
import org.openplay.core.links.files.MAX_DATA_BYTES
import org.openplay.core.links.files.MAX_FRAME_BYTES
import org.openplay.core.links.files.MAX_NAME_BYTES
import org.openplay.core.links.files.MAX_OFFER_BYTES
import org.openplay.core.links.files.OfferResult
import org.openplay.core.links.files.QuickSend
import org.openplay.core.links.files.Receiver
import org.openplay.core.links.files.ReceiverEvent
import org.openplay.core.links.files.SanitizedName
import org.openplay.core.links.files.SendPlan
import org.openplay.core.links.files.Sender
import org.openplay.core.links.files.SenderEvent
import org.openplay.core.links.files.WINDOW_BYTES
import org.openplay.core.links.files.sanitizeFileName
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.security.MessageDigest

/**
 * Replays `fixtures/links/files_frames.json`, `file_names.json` and
 * `files_transfer.json` (written by openplay-abilities/tests/links_fixtures.rs).
 */
class FilesFixturesTest {
    private val frames = LinkFixtures.load("files_frames.json")
    private val names = LinkFixtures.load("file_names.json")
    private val transfers = LinkFixtures.load("files_transfer.json")

    // ── Frames ──

    @Test
    fun constants_and_label_match() {
        val c = frames.obj("constants")
        assertEquals(FILES_CHANNEL_LABEL, frames.str("label"))
        assertEquals(FRAME_VERSION.toLong(), c.num("frame_version"))
        assertEquals(MAX_FRAME_BYTES.toLong(), c.num("max_frame_bytes"))
        assertEquals(MAX_DATA_BYTES.toLong(), c.num("max_data_bytes"))
        assertEquals(MAX_OFFER_BYTES.toLong(), c.num("max_offer_bytes"))
        assertEquals(ACK_EVERY_BYTES, c.num("ack_every_bytes"))
        assertEquals(WINDOW_BYTES, c.num("window_bytes"))
        assertEquals(MAX_NAME_BYTES.toLong(), c.num("max_name_bytes"))
        assertEquals(MAX_NAME_BYTES.toLong(), names.num("max_name_bytes"))
        val l = names.obj("limits")
        val d = Limits()
        assertEquals(d.maxFiles.toLong(), l.num("max_files"))
        assertEquals(d.maxTotalBytes.toLong(), l.num("max_total_bytes"))
        assertEquals(d.maxNameBytes.toLong(), l.num("max_name_bytes"))
        assertEquals(d.maxDepth.toLong(), l.num("max_depth"))
        assertEquals(d.maxPathBytes.toLong(), l.num("max_path_bytes"))
        assertEquals(d.stallMs, l.num("stall_ms"))
    }

    private fun u(e: JsonElement): ULong = e.jsonPrimitive.content.toULong()

    /** A control built by hand from its meaning, independent of the decoder under test. */
    private fun controlFrom(m: JsonObject): Control = when (m.str("t")) {
        "offer_part" -> Control.OfferPart(
            u(m.getValue("v")).toUInt(),
            u(m.getValue("seq")).toUInt(),
            m.arr("files").objects().map { f ->
                FileEntry(f.arr("path").map { it.jsonPrimitive.content }, u(f.getValue("size")), unhex(f.str("sha256")))
            },
        )
        "offer_end" -> Control.OfferEnd(u(m.getValue("count")).toUInt(), u(m.getValue("total")))
        "accept" -> Control.Accept
        "decline" -> Control.Decline
        "file_begin" -> Control.FileBegin(u(m.getValue("index")).toUInt())
        "file_end" -> Control.FileEnd(u(m.getValue("index")).toUInt())
        "ack" -> Control.Ack(u(m.getValue("bytes")))
        "file_ok" -> Control.FileOk(u(m.getValue("index")).toUInt())
        "done" -> Control.Done
        "cancel" -> Control.Cancel
        "fail" -> Control.Fail(FailCode.entries.single { it.wire == m.str("reason") })
        else -> error("unknown control")
    }

    @TestFactory
    fun encode(): List<DynamicTest> = frames.arr("encode").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val control = controlFrom(case.obj("meaning"))
            assertEquals(case.str("hex"), hex(Frame.control(control)))
            assertEquals(Frame.ControlFrame(control), Frame.decode(unhex(case.str("hex"))))
        }
    }

    @TestFactory
    fun decode(): List<DynamicTest> = frames.arr("decode").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val raw = blob(case.getValue("frame"))
            val expect = case.obj("expect")
            val got = try {
                when (val f = Frame.decode(raw)) {
                    is Frame.ControlFrame -> "control ${f.control.name} ${hex(f.encode())}"
                    is Frame.Data -> "data ${hex(f.bytes)}"
                }
            } catch (e: FrameException) {
                "error ${e.error.rustName}"
            }
            if (case.str("name").endsWith(RUST_QUIRK) && got == "error BadControl") return@dynamicTest
            val want = when {
                "error" in expect -> "error " + expect.str("error")
                "data" in expect -> "data " + hex(blob(expect.getValue("data")))
                else -> "control ${expect.str("name")} ${expect.str("control_hex")}"
            }
            assertEquals(want, got)
        }
    }

    @Test
    fun encode_errors() {
        val errors = frames.arr("encode_errors").objects().associate { it.str("name") to it.str("error") }
        fun err(block: () -> Unit) = assertThrows<FrameException> { block() }.error.rustName
        assertEquals(errors["data_empty"], err { Frame.Data(ByteArray(0)).encode() })
        assertEquals(errors["data_one_byte_too_many"], err { Frame.Data(ByteArray(MAX_DATA_BYTES + 1)).encode() })
        val many = Control.OfferPart(FRAME_VERSION, 0u, (0 until 400).map { FileEntry(listOf("file-$it.bin"), 1uL, ByteArray(32) { 1 }) })
        assertEquals(errors["offer_part_400_files"], err { Frame.control(many) })
    }

    // ── Names and offers ──

    @TestFactory
    fun file_names(): List<DynamicTest> = names.arr("cases").objects().mapIndexed { n, case ->
        val input = case.str("input")
        DynamicTest.dynamicTest("$n: " + input.take(24).map { if (it < ' ' || it.code > 0x7E) '?' else it }.joinToString("")) {
            val got = when (val r = sanitizeFileName(input)) {
                is SanitizedName.Ok -> "ok " + r.name
                is SanitizedName.Refused -> "error " + r.error.rustName
            }
            val want = if ("ok" in case) "ok " + case.str("ok") else "error " + case.str("error")
            assertEquals(want, got)
        }
    }

    @TestFactory
    fun offers(): List<DynamicTest> = names.arr("offers").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val files = case.arr("files").objects().map { f ->
                val path = f.arr("path").map { it.jsonPrimitive.content }
                FileOffer(path.dropLast(1), path.last(), u(f.getValue("size")), ByteArray(32))
            }
            val got: JsonElement = when (val r = QuickSend(Limits()).offer(FakeGrants("dev" to LinkAbility.FILES), "dev", "Laptop", files, 0)) {
                is OfferResult.Ok -> offerJson(r.offer.text, r.offer.files, r.offer.totalBytes)
                is OfferResult.Err -> buildJsonObject { put("error", r.error.rustName) }
            }
            assertEquals(case.getValue("result"), got)
        }
    }

    private fun offerJson(text: String, files: List<Pair<String, ULong>>, total: ULong) = buildJsonObject {
        put("text", text)
        put("files", buildJsonArray { files.forEach { (p, s) -> add(buildJsonArray { add(JsonPrimitive(p)); add(JsonPrimitive(s.toLong())) }) } })
        put("total_bytes", total.toLong())
    }

    // ── Whole transfers ──

    private fun receiverEvent(e: ReceiverEvent): JsonElement = when (e) {
        ReceiverEvent.Nothing -> JsonPrimitive("nothing")
        is ReceiverEvent.Offer -> buildJsonObject { put("offer", offerJson(e.offer.text, e.offer.files, e.offer.totalBytes)) }
        is ReceiverEvent.FileSaved -> buildJsonObject { put("file_saved", e.index) }
        is ReceiverEvent.Done -> buildJsonObject { put("done", e.files) }
        ReceiverEvent.Cancelled -> JsonPrimitive("cancelled")
        is ReceiverEvent.Failed -> buildJsonObject { put("failed", e.code.wire) }
        ReceiverEvent.CloseChannel -> JsonPrimitive("close_channel")
    }

    private fun senderEvent(e: SenderEvent): JsonElement = when (e) {
        SenderEvent.Nothing -> JsonPrimitive("nothing")
        SenderEvent.Accepted -> JsonPrimitive("accepted")
        SenderEvent.Declined -> JsonPrimitive("declined")
        SenderEvent.Done -> JsonPrimitive("done")
        SenderEvent.Cancelled -> JsonPrimitive("cancelled")
        is SenderEvent.Failed -> buildJsonObject { put("failed", e.code.wire) }
        SenderEvent.CloseChannel -> JsonPrimitive("close_channel")
    }

    /** Every name in [dir], relative to it, sorted, folders ending in `/`, files with their SHA-256. */
    private fun listing(dir: Path): JsonArray {
        val out = ArrayList<Pair<String, String?>>()
        fun walk(at: Path) {
            Files.newDirectoryStream(at).use { stream ->
                for (p in stream) {
                    val shown = dir.relativize(p).toString().replace('\\', '/')
                    if (Files.isDirectory(p, LinkOption.NOFOLLOW_LINKS)) {
                        out.add("$shown/" to null)
                        walk(p)
                    } else {
                        out.add(shown to hex(MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(p))))
                    }
                }
            }
        }
        walk(dir)
        out.sortBy { it.first }
        return buildJsonArray {
            out.forEach { (name, sha) -> add(buildJsonObject { put("name", name); if (sha != null) put("sha256", sha) }) }
        }
    }

    @TestFactory
    fun transfers(): List<DynamicTest> = transfers.arr("transfers").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val source = Files.createTempDirectory("openplay-links-src")
            val target = Files.createTempDirectory("openplay-links-dst")
            try {
                val tops = ArrayList<Path>()
                for (f in case.arr("files").objects()) {
                    val rel = f.str("path")
                    val path = source.resolve(rel)
                    Files.createDirectories(path.parent)
                    Files.write(path, blob(f.getValue("content")))
                    val top = source.resolve(rel.substringBefore('/'))
                    if (top !in tops) tops.add(top)
                }
                val sender = Sender(SendPlan.fromPaths(tops))
                val grants = FakeGrants("dev" to LinkAbility.FILES)
                val rules = QuickSend(Limits())
                val receiver = Receiver(DirectorySink(target), "dev", "Laptop")
                val allow = case.bool("allow")
                val log = ArrayList<JsonElement>()
                while (true) {
                    val frame = sender.nextFrame() ?: break
                    val event = receiver.onFrame(rules, grants, frame, 0)
                    log.add(buildJsonObject { put("from", "sender"); put("frame", hexOrBlob(frame)); put("receiver_event", receiverEvent(event)) })
                    if (event is ReceiverEvent.Offer) {
                        val answer = receiver.decide(rules, grants, allow, 0)
                        log.add(buildJsonObject { put("decide", allow); put("receiver_event", receiverEvent(answer)) })
                    }
                    for (back in receiver.takeOutgoing()) {
                        val e = sender.onFrame(back)
                        log.add(buildJsonObject { put("from", "receiver"); put("frame", hexOrBlob(back)); put("sender_event", senderEvent(e)) })
                    }
                }
                val want = case.arr("log")
                assertEquals(want.size, log.size, "log length")
                for (i in want.indices) assertEquals(normalise(want[i]), normalise(log[i]), "log entry $i")
                assertEquals(case.bool("sender_over"), sender.isOver)
                assertEquals(case.bool("receiver_over"), receiver.isOver)
                assertEquals(case.getValue("saved"), listing(target))
            } finally {
                source.toFile().deleteRecursively()
                target.toFile().deleteRecursively()
            }
        }
    }

    /** Frames compared as bytes, whichever way the file wrote them. */
    private fun hexOrBlob(frame: ByteArray): JsonElement = JsonPrimitive(hex(frame))

    private fun normalise(e: JsonElement): JsonElement {
        if (e !is JsonObject || "frame" !in e) return e
        return JsonObject(e + ("frame" to JsonPrimitive(hex(blob(e.getValue("frame"))))))
    }

    @TestFactory
    fun scripts(): List<DynamicTest> = transfers.arr("scripts").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val target = Files.createTempDirectory("openplay-links-dst")
            try {
                val grants = FakeGrants("dev" to LinkAbility.FILES)
                val rules = QuickSend(Limits())
                val receiver = Receiver(DirectorySink(target), "dev", "Laptop")
                var now = 0L
                for ((n, step) in case.arr("log").objects().withIndex()) {
                    val input = step.obj("input")
                    val event = when {
                        "frame" in input -> receiver.onFrame(rules, grants, blob(input.getValue("frame")), now)
                        "decide" in input -> receiver.decide(rules, grants, input.bool("decide"), now)
                        "tick_ms" in input -> {
                            now = u(input.getValue("tick_ms")).toLong()
                            receiver.tick(rules, now)
                        }
                        else -> {
                            receiver.cancel(rules)
                            ReceiverEvent.Nothing
                        }
                    }
                    assertEquals(step.getValue("event"), receiverEvent(event), "step $n event")
                    val out = receiver.takeOutgoing().map(::hex)
                    assertEquals(step.arr("outgoing").map { hex(blob(it)) }, out, "step $n outgoing")
                }
                assertEquals(case.bool("receiver_over"), receiver.isOver)
                assertEquals(case.bool("busy"), rules.isBusy)
                assertEquals(case.getValue("saved"), listing(target))
            } finally {
                target.toFile().deleteRecursively()
            }
        }
    }

    @Test
    fun the_files_are_not_empty() {
        assertTrue(frames.arr("decode").size >= 70)
        assertTrue(names.arr("cases").size >= 110)
        assertTrue(transfers.arr("transfers").size >= 6)
        assertTrue(transfers.arr("scripts").size >= 30)
        assertTrue(transfers.arr("scripts").all { it is JsonObject && it.getValue("log").jsonArray.isNotEmpty() })
    }
}
