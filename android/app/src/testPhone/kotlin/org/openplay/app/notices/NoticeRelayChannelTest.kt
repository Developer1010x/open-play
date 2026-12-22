package org.openplay.app.notices

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import org.openplay.core.notices.NoticeRead
import org.openplay.core.notices.NoticeReader
import org.openplay.core.notices.PostedNotification

/** Notice Sync over the `notices` data channel, read back with the computer's own reader. */
class NoticeRelayChannelTest {
    private class Channel : DataChannel {
        override val label = "notices"
        val sent = mutableListOf<ByteArray>()
        var busy = false
        var closed = false
        override fun send(message: ByteArray): SendResult = when {
            closed -> SendResult.CLOSED
            busy -> SendResult.BUSY
            else -> SendResult.SENT.also { sent += message }
        }
        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {}
        override fun close() {
            closed = true
        }
    }

    private class View(
        override val visibility: PostedNotification.Visibility,
        private val pv: PostedNotification.PublicVersion? = null,
        override val key: String = "0|com.chat|1|t|10001",
    ) : NotificationView {
        override val packageName = "com.chat"
        override val postTimeMs = 1_700_000_000_000L
        var publicReads = 0
        override fun title() = "Alice"
        override fun text() = "the secret text"
        override fun appLabel() = "Chat"
        override fun publicVersion(): PostedNotification.PublicVersion? {
            publicReads++
            return pv
        }
    }

    private val reader = NoticeReader(0)

    private fun read(ch: Channel) = ch.sent.map { reader.read(it, 0) }

    private fun relay(allowed: Boolean = true) =
        NoticeRelay(clock = { 0L }, initialAllowList = if (allowed) listOf("com.chat") else emptyList())

    @Test
    fun `a public notice is posted on the channel and withdrawn when removed`() {
        val r = relay()
        val ch = Channel()
        r.attachChannel(ch) {}
        val v = View(PostedNotification.Visibility.PUBLIC)
        r.onPosted(v)
        r.onRemoved(v.key)
        val got = read(ch)
        assertEquals(2, got.size)
        val post = got[0] as NoticeRead.Post
        assertEquals("Alice", post.raw.title)
        assertTrue(got[1] is NoticeRead.Withdraw)
        assertEquals(post.raw.id, (got[1] as NoticeRead.Withdraw).id)
    }

    @Test
    fun `a private notice goes only as its public version`() {
        val r = relay()
        val ch = Channel()
        r.attachChannel(ch) {}
        r.onPosted(View(PostedNotification.Visibility.PRIVATE, PostedNotification.PublicVersion("New message", "Open to read")))
        val post = read(ch).single() as NoticeRead.Post
        assertEquals("New message", post.raw.title)
        assertEquals("Open to read", post.raw.body)
        assertTrue(!post.raw.body.contains("secret") && post.raw.title != "Alice")
    }

    @Test
    fun `a private notice with no public version and a secret one are never sent`() {
        val r = relay()
        val ch = Channel()
        r.attachChannel(ch) {}
        r.onPosted(View(PostedNotification.Visibility.PRIVATE, null))
        val secret = View(PostedNotification.Visibility.SECRET, PostedNotification.PublicVersion("x", "y"))
        r.onPosted(secret)
        assertTrue(ch.sent.isEmpty())
        assertEquals(0, secret.publicReads)
        assertEquals(1L, r.counts().secret)
    }

    @Test
    fun `the allow list is empty by default, so nothing is read or sent`() {
        val r = NoticeRelay(clock = { 0L })
        val ch = Channel()
        r.attachChannel(ch) {}
        val v = View(PostedNotification.Visibility.PRIVATE, PostedNotification.PublicVersion("a", "b"))
        r.onPosted(v)
        assertTrue(ch.sent.isEmpty())
        assertEquals(0, v.publicReads)
    }

    @Test
    fun `a busy channel holds messages until flushed, and detach closes it`() {
        val r = relay()
        val ch = Channel()
        r.attachChannel(ch) {}
        ch.busy = true
        r.onPosted(View(PostedNotification.Visibility.PUBLIC))
        assertTrue(ch.sent.isEmpty())
        ch.busy = false
        r.flushChannel()
        assertEquals(1, ch.sent.size)
        r.detach()
        assertTrue(ch.closed)
        r.onPosted(View(PostedNotification.Visibility.PUBLIC, key = "0|com.chat|2|t|10001"))
        assertEquals(1, ch.sent.size)
    }

    @Test
    fun `a channel that closes under us ends reading and says so`() {
        val r = relay()
        val ch = Channel()
        var told = 0
        r.attachChannel(ch) { told++ }
        ch.closed = true
        r.onPosted(View(PostedNotification.Visibility.PUBLIC))
        assertEquals(1, told)
    }
}
