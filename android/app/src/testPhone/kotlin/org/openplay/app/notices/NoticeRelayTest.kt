package org.openplay.app.notices

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.notices.NoticeLimits
import org.openplay.core.notices.NoticeMessage
import org.openplay.core.notices.PostedNotification

/** The listener's side of Notice Sync, on the JVM with a fake notification. */
class NoticeRelayTest {
    private var now = 0L

    /** A notification that counts every read of its content. */
    private class FakeView(
        override val packageName: String,
        override val key: String = "0|$packageName|1|tag|10001",
        override val visibility: PostedNotification.Visibility = PostedNotification.Visibility.PUBLIC,
        private val title: String = "Alice",
        private val text: String = "hello",
    ) : NotificationView {
        var contentReads = 0
        override val postTimeMs = 1_700_000_000_000L

        override fun title(): CharSequence {
            contentReads++
            return title
        }

        override fun text(): CharSequence {
            contentReads++
            return text
        }

        override fun appLabel(): String {
            contentReads++
            return "Chat"
        }
    }

    private fun relay(vararg allowed: String) = NoticeRelay(clock = { now }, initialAllowList = allowed.toList())

    @Test
    fun `an app not on the list is never read and nothing is sent`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        val other = FakeView("com.other")
        r.onPosted(other)
        assertEquals(0, other.contentReads)
        assertTrue(t.messages().isEmpty())
        assertEquals(1, r.counts().notRead)
    }

    @Test
    fun `nothing is read or sent while no computer is attached`() {
        val r = relay("com.allowed")
        val v = FakeView("com.allowed")
        r.onPosted(v)
        assertEquals(0, v.contentReads)
        assertFalse(r.mayRead("com.allowed"))
        assertEquals(1, r.counts().notRead)
        assertEquals(0, r.counts().postsSent)
    }

    @Test
    fun `an allowed app reaches the transport, cleaned, under an hmac id`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        val v = FakeView("com.allowed", title = "Bank\u202Eevil", text = "a\n\n\nb")
        r.onPosted(v)
        val post = t.posts().single()
        assertEquals("com.allowed", post.notice.appId)
        assertEquals("Chat", post.notice.appLabel)
        assertEquals("Bankevil", post.notice.title)
        assertEquals("a\nb", post.notice.body)
        assertEquals(32, post.notice.id.length)
        assertFalse(post.notice.id.contains("com.allowed"))
    }

    @Test
    fun `a dismissal follows a sent notice and only that`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        val v = FakeView("com.allowed")
        r.onPosted(v)
        r.onRemoved(v.key)
        r.onRemoved("0|com.other|1|x|1")
        assertEquals(listOf(NoticeMessage.Withdraw(t.posts().single().notice.id)), t.withdrawals())
    }

    @Test
    fun `a secret notice is not read and not sent`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        val v = FakeView("com.allowed", visibility = PostedNotification.Visibility.SECRET)
        r.onPosted(v)
        assertEquals(0, v.contentReads)
        assertTrue(t.messages().isEmpty())
        assertEquals(1, r.counts().secret)
    }

    @Test
    fun `allowing during a session takes effect, disallowing withdraws what was sent`() {
        val r = relay()
        val t = InMemoryNoticeTransport()
        r.attach(t)
        r.onPosted(FakeView("com.late"))
        assertTrue(t.messages().isEmpty())
        r.allowApp("com.late")
        r.onPosted(FakeView("com.late"))
        assertEquals(1, t.posts().size)
        assertTrue(r.disallowApp("com.late"))
        assertEquals(1, t.withdrawals().size)
        val after = FakeView("com.late", key = "k2")
        r.onPosted(after)
        assertEquals(0, after.contentReads)
        assertEquals(1, t.posts().size)
    }

    @Test
    fun `after detach nothing more is sent`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        r.detach()
        r.onPosted(FakeView("com.allowed"))
        assertTrue(t.messages().isEmpty())
    }

    @Test
    fun `the rate limit of core-notices applies`() {
        val r = relay("com.allowed")
        val t = InMemoryNoticeTransport()
        r.attach(t)
        repeat(NoticeLimits.PER_APP_RATE_MAX + 3) { r.onPosted(FakeView("com.allowed", key = "k$it")) }
        assertEquals(NoticeLimits.PER_APP_RATE_MAX, t.posts().size)
        assertEquals(3, r.counts().rateLimited)
    }

    @Test
    fun `a saved list is restored under the allow-list rules`() {
        val saved = listOf("bad id", "", "com.ok") + (0 until NoticeLimits.MAX_ALLOWED_APPS + 10).map { "a.app$it" }
        val list = restoreAllowList(saved)
        assertEquals(NoticeLimits.MAX_ALLOWED_APPS, list.size)
        assertFalse(list.isAllowed("bad id"))
        assertTrue(restoreAllowList(emptyList()).isEmpty())
    }

    @Test
    fun `reader checks the app before touching content`() {
        val v = FakeView("com.other")
        assertNull(readNotification(v) { false })
        assertEquals(0, v.contentReads)
    }
}
