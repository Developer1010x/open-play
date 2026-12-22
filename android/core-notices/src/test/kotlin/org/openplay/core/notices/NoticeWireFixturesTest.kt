package org.openplay.core.notices

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import java.io.File

/**
 * Replays fixtures/notices/wire.json, written by
 * crates/abilities/openplay-abilities/tests/notice_fixtures.rs: the bytes of
 * every post and withdraw, and what the computer's reader makes of each input.
 * Then the phone's channel and its rule for private notices.
 */
class NoticeWireFixturesTest {
    private val wire: JsonObject by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        Json.parseToJsonElement(File(path, "notices/wire.json").readText()).jsonObject
    }

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    /** A Rust `u64` as Kotlin's `Long`, bit for bit. */
    private fun JsonObject.u64(k: String) = getValue(k).jsonPrimitive.content.toULong().toLong()

    private fun raw(o: JsonObject) =
        RawNotice(o.str("id"), o.str("app_id"), o.str("app_label"), o.str("title"), o.str("body"), o.u64("posted_at_ms"))

    private fun rawJson(r: RawNotice): JsonElement = buildJsonObject {
        put("id", r.id)
        put("app_id", r.appId)
        put("app_label", r.appLabel)
        put("title", r.title)
        put("body", r.body)
        put("posted_at_ms", JsonPrimitive(r.postedAtMs.toULong().toString().toBigInteger()))
    }

    private fun unhex(s: String) = ByteArray(s.length / 2) { s.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }

    @Test
    fun `the constants match Rust`() {
        assertEquals(NoticeWire.LABEL, wire.str("label"))
        assertEquals(NoticeWire.MAX_MESSAGE_BYTES.toLong(), wire.getValue("max_message_bytes").jsonPrimitive.long)
        assertEquals(NoticeWire.MAX_MESSAGES_PER_WINDOW.toLong(), wire.getValue("max_messages_per_window").jsonPrimitive.long)
        assertEquals(NoticeWire.WINDOW_MS, wire.getValue("window_ms").jsonPrimitive.long)
    }

    @Test
    fun `a cleaned notice is written byte for byte as Rust writes it`() {
        for (c in wire.getValue("post").jsonArray.map { it.jsonObject }) {
            val n = sanitize(raw(c.getValue("raw").jsonObject))
            val bytes = NoticeWire.post(n)!!
            assertEquals(c.str("wire"), hex(bytes), c.str("name"))
            assertTrue(bytes.size <= NoticeWire.MAX_MESSAGE_BYTES)
        }
        for (c in wire.getValue("withdraw").jsonArray.map { it.jsonObject }) {
            val idJson = c.getValue("id")
            val id = if (idJson is JsonPrimitive) {
                idJson.content
            } else {
                val o = idJson.jsonObject
                o.str("repeat").repeat(o.getValue("length").jsonPrimitive.long.toInt())
            }
            val want = c.getValue("wire").takeIf { it != JsonNull }?.jsonPrimitive?.content
            assertEquals(want, NoticeWire.withdraw(id)?.let(::hex))
        }
    }

    @Test
    fun `every input is read as Rust reads it`() {
        for (c in wire.getValue("decode").jsonArray.map { it.jsonObject }) {
            val got: JsonElement = when (val r = NoticeReader(0).read(unhex(c.str("wire")), 0)) {
                is NoticeRead.Post -> buildJsonObject { put("post", rawJson(r.raw)) }
                is NoticeRead.Withdraw -> buildJsonObject { put("withdraw", r.id) }
                is NoticeRead.Broken -> buildJsonObject { put("error", r.error.rustName) }
            }
            assertEquals(c.getValue("result"), got, c.str("name"))
        }
    }

    @Test
    fun `messages are counted in the same windows`() {
        val m = unhex(wire.str("flood_message"))
        val reader = NoticeReader(0)
        for (f in wire.getValue("flood").jsonArray.map { it.jsonObject }) {
            val now = f.getValue("now").jsonPrimitive.long
            val results = (0 until f.getValue("count").jsonPrimitive.long.toInt()).map {
                when (val r = reader.read(m, now)) {
                    is NoticeRead.Broken -> r.error.rustName
                    else -> "ok"
                }
            }
            assertEquals(f.getValue("ok").jsonPrimitive.long.toInt(), results.count { it == "ok" }, "at $now")
            assertEquals(f.str("last"), results.last(), "at $now")
        }
    }

    // ── The phone's end ─────────────────────────────────────────────────────────

    private class FakeChannel : DataChannel {
        val sent = mutableListOf<ByteArray>()
        var busy = false
        var gone = false
        var closedByUs = false
        override val label = "notices"

        override fun send(message: ByteArray): SendResult = when {
            gone -> SendResult.CLOSED
            busy -> SendResult.BUSY
            else -> SendResult.SENT.also { sent += message }
        }

        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {}

        override fun close() {
            closedByUs = true
        }
    }

    private fun posted(visibility: PostedNotification.Visibility, publicVersion: PostedNotification.PublicVersion? = null) =
        PostedNotification("k1", "com.chat", "Chat", "Alice: the door code is 4711", "see you", 5, visibility, publicVersion)

    @Test
    fun `what the phone sends, the computer reads and shows the same`() {
        val ch = FakeChannel()
        val source = NoticeSource({ 0L })
        source.grant()
        source.allowApp("com.chat")
        val phone = NoticeChannel(ch, source)
        assertEquals(1, phone.deliver(source.onPosted(posted(PostedNotification.Visibility.PUBLIC))))
        assertEquals(1, phone.deliver(source.onRemoved("k1")))
        val reader = NoticeReader(0)
        val post = reader.read(ch.sent[0], 0) as NoticeRead.Post
        assertEquals("Alice: the door code is 4711", sanitize(post.raw).title)
        val withdraw = reader.read(ch.sent[1], 0) as NoticeRead.Withdraw
        assertEquals(post.raw.id, withdraw.id)
    }

    @Test
    fun `a private notice goes only as its public version, and not at all without one`() {
        val ch = FakeChannel()
        val source = NoticeSource({ 0L })
        source.grant()
        source.allowApp("com.chat")
        val phone = NoticeChannel(ch, source)

        val none = source.onPosted(posted(PostedNotification.Visibility.PRIVATE))
        assertEquals(Outcome.Dropped(DropReason.PRIVATE_NO_PUBLIC_VERSION), none)
        assertEquals(0, phone.deliver(none))
        assertEquals(1L, source.stats().privateNoPublicVersion)

        val pub = PostedNotification.PublicVersion("Chat", "1 new message")
        phone.deliver(source.onPosted(posted(PostedNotification.Visibility.PRIVATE, pub)))
        val read = NoticeReader(0).read(ch.sent.single(), 0) as NoticeRead.Post
        assertEquals("Chat", read.raw.title)
        assertEquals("1 new message", read.raw.body)
        val bytes = String(ch.sent.single(), Charsets.UTF_8)
        assertFalse(bytes.contains("4711") || bytes.contains("see you"), "private text left the phone")

        // A secret one never goes, public version or not.
        assertEquals(
            Outcome.Dropped(DropReason.SECRET),
            source.onPosted(posted(PostedNotification.Visibility.SECRET, pub)),
        )
    }

    @Test
    fun `a busy channel keeps order, a withdraw takes back a waiting post, and a closed one revokes the source`() {
        val ch = FakeChannel()
        val source = NoticeSource({ 0L })
        source.grant()
        source.allowApp("com.chat")
        var closed = 0
        val phone = NoticeChannel(ch, source) { closed++ }
        ch.busy = true
        phone.deliver(source.onPosted(posted(PostedNotification.Visibility.PUBLIC)))
        phone.deliver(source.onRemoved("k1"))
        assertTrue(ch.sent.isEmpty())
        ch.busy = false
        phone.flush()
        // The post never went, so only the withdraw does (harmless if nothing was shown).
        assertEquals(listOf(0x02), ch.sent.map { it[0].toInt() })
        ch.gone = true
        phone.deliver(source.onPosted(posted(PostedNotification.Visibility.PUBLIC)))
        assertEquals(1, closed)
        assertEquals(Outcome.Dropped(DropReason.NOT_GRANTED), source.onPosted(posted(PostedNotification.Visibility.PUBLIC)))
        phone.close()
        assertFalse(ch.closedByUs, "already closed by the peer")
    }

    private fun notice(id: String, title: String = "t") =
        sanitize(RawNotice(id, "com.chat", "Chat", title, "b", 5))

    @Test
    fun `a busy channel holds at most MAX_PENDING messages and a newer post replaces a waiting one`() {
        val ch = FakeChannel()
        val phone = NoticeChannel(ch, NoticeSource({ 0L }))
        ch.busy = true
        phone.deliver(Outcome.Send(listOf(NoticeMessage.Post(notice("x", "first")))))
        phone.deliver(Outcome.Send(listOf(NoticeMessage.Post(notice("x", "second")))))
        for (i in 0 until 3 * NoticeWire.MAX_MESSAGES_PER_WINDOW) {
            phone.deliver(Outcome.Send(listOf(NoticeMessage.Withdraw("w$i"))))
        }
        assertTrue(NoticeChannel.MAX_PENDING < NoticeWire.MAX_MESSAGES_PER_WINDOW)
        ch.busy = false
        phone.flush()
        assertEquals(NoticeChannel.MAX_PENDING, ch.sent.size)
        assertEquals(3L * NoticeWire.MAX_MESSAGES_PER_WINDOW + 1 - NoticeChannel.MAX_PENDING, phone.dropped)
        // The waiting post was dropped first; what went is the newest withdraws, in order.
        assertTrue(ch.sent.all { it[0].toInt() == 0x02 })
        val last = NoticeReader(0).read(ch.sent.last(), 0) as NoticeRead.Withdraw
        assertEquals("w${3 * NoticeWire.MAX_MESSAGES_PER_WINDOW - 1}", last.id)

        // A newer post for the same id replaces the waiting one in place.
        val ch2 = FakeChannel()
        val phone2 = NoticeChannel(ch2, NoticeSource({ 0L }))
        ch2.busy = true
        phone2.deliver(Outcome.Send(listOf(NoticeMessage.Post(notice("x", "first")))))
        phone2.deliver(Outcome.Send(listOf(NoticeMessage.Post(notice("y")))))
        phone2.deliver(Outcome.Send(listOf(NoticeMessage.Post(notice("x", "second")))))
        ch2.busy = false
        phone2.flush()
        val reader = NoticeReader(0)
        val titles = ch2.sent.map { sanitize((reader.read(it, 0) as NoticeRead.Post).raw).title }
        assertEquals(listOf("second", "t"), titles)
    }

    @Test
    fun `a post that would not fit is not written`() {
        assertEquals(null, NoticeWire.postBytes(1, listOf("i", "a", "A", "x".repeat(65_536), "")))
        assertEquals(null, NoticeWire.postBytes(1, listOf("i", "a", "A", "", "x".repeat(NoticeWire.MAX_MESSAGE_BYTES))))
        assertTrue(NoticeWire.postBytes(1, listOf("i", "a", "A", "t", "b")) != null)
    }

    /** Kinds are frozen: an incompatible change is a new ability name (docs/architecture.md). */
    @Test
    fun `the kinds are exactly the frozen set`() {
        for (b in 0..255) {
            val r = NoticeReader(0).read(byteArrayOf(b.toByte()), 0)
            val unknown = r is NoticeRead.Broken && r.error == NoticeWireError.UNKNOWN_KIND
            assertEquals(b !in setOf(1, 2), unknown, "kind $b: kinds are frozen; a new format needs a new ability name")
        }
    }
}
