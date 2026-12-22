package org.openplay.core.notices

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The tests of notice_sync/tests.rs that apply to the phone, plus the rules
 * only the phone has (listener input, ids, secret notices, dismissals).
 */
class NoticeSourceTest {
    private var now = 0L

    private fun raw(id: String, app: String) = RawNotice(id, app, "Chat", "Alice", "hello", 1)

    private fun source(vararg apps: String, granted: Boolean = true) =
        NoticeSource(clock = { now }, ids = NoticeIds(ByteArray(32) { 7 })).apply {
            apps.forEach { allowApp(it) }
            if (granted) grant()
        }

    private fun posted(key: String, app: String, vis: PostedNotification.Visibility = PostedNotification.Visibility.PUBLIC) =
        PostedNotification(key, app, "Chat", "Alice", "hello", 5, vis)

    private fun refused(r: RawNotice): NoticeError = assertThrows(NoticeException::class.java) { sanitize(r) }.error

    // ---- sanitize ----

    @Test
    fun `hidden and bidi characters are stripped`() {
        val n = sanitize(
            raw("1", "a.b").copy(
                title = "Bank\u202Egnihtemos\u200B\u0007\u0000!",
                body = "pay\u2066now\uE000",
                appLabel = "Pa\u202Ey",
            ),
        )
        assertEquals("Bankgnihtemos!", n.title)
        assertEquals("paynow", n.body)
        assertEquals("Pay", n.appLabel)
    }

    @Test
    fun `title cannot fake lines but body keeps them`() {
        val n = sanitize(raw("1", "a.b").copy(title = "one\ntwo\r\nthree\tfour", body = "a\n\n\nb\r\nc"))
        assertEquals("one two three four", n.title)
        assertEquals("a\nb\nc", n.body)
    }

    @Test
    fun `long text is cut at the limit`() {
        val r = raw("1", "a.b").copy(
            title = "t".repeat(NoticeLimits.MAX_TITLE_CHARS + 50),
            body = "é".repeat(NoticeLimits.MAX_BODY_CHARS + 1),
        )
        val n = sanitize(r)
        assertEquals(NoticeLimits.MAX_TITLE_CHARS, n.title.codePointCount(0, n.title.length))
        assertTrue(n.title.endsWith("…"))
        assertEquals(NoticeLimits.MAX_BODY_CHARS, n.body.codePointCount(0, n.body.length))
        val exact = sanitize(r.copy(title = "t".repeat(NoticeLimits.MAX_TITLE_CHARS))).title
        assertEquals(NoticeLimits.MAX_TITLE_CHARS, exact.length)
        assertFalse(exact.contains('…'))
    }

    @Test
    fun `a cut never splits a surrogate pair`() {
        val n = sanitize(raw("1", "a.b").copy(title = "\uD83D\uDE00".repeat(NoticeLimits.MAX_TITLE_CHARS + 1)))
        assertEquals(NoticeLimits.MAX_TITLE_CHARS, n.title.codePointCount(0, n.title.length))
        assertEquals("\uD83D\uDE00".repeat(NoticeLimits.MAX_TITLE_CHARS - 1) + "…", n.title)
    }

    @Test
    fun `absurd input is refused before it is scanned`() {
        val e = refused(raw("1", "a.b").copy(body = "x".repeat(NoticeLimits.MAX_RAW_FIELD_BYTES + 1)))
        assertEquals(NoticeError(NoticeError.Kind.TOO_LONG, NoticeField.BODY), e)
    }

    @Test
    fun `bad ids are refused not repaired`() {
        assertEquals(NoticeError.Kind.EMPTY, refused(raw("", "a.b")).kind)
        assertEquals(NoticeError.Kind.BAD_CHAR, refused(raw("a b", "a.b")).kind)
        assertEquals(NoticeError.Kind.BAD_CHAR, refused(raw("a\u202Eb", "a.b")).kind)
        assertEquals(NoticeError.Kind.TOO_LONG, refused(raw("i".repeat(NoticeLimits.MAX_ID_CHARS + 1), "a.b")).kind)
        assertEquals(
            NoticeError(NoticeError.Kind.TOO_LONG, NoticeField.APP_ID),
            refused(raw("1", "a".repeat(NoticeLimits.MAX_APP_ID_CHARS + 1))),
        )
    }

    @Test
    fun `a lone surrogate is refused in an id and dropped from text`() {
        // A Rust string cannot hold one; the phone must not send one.
        assertEquals(NoticeError.Kind.BAD_CHAR, refused(raw("a\uD800b", "a.b")).kind)
        assertEquals("ab", sanitize(raw("1", "a.b").copy(title = "a\uDC00b")).title)
    }

    @Test
    fun `a notice with no visible text is refused`() {
        val r = raw("1", "a.b").copy(title = "\u200B ", body = "\u202E")
        assertEquals(NoticeError(NoticeError.Kind.NO_TEXT, null), refused(r))
        sanitize(r.copy(body = "x"))
    }

    // ---- allow list ----

    @Test
    fun `nothing is allowed by default`() {
        val s = source()
        assertTrue(s.apps.isEmpty())
        assertEquals(Outcome.Dropped(DropReason.UNKNOWN_APP), s.post(raw("1", "a.b")))
        assertEquals(Outcome.Dropped(DropReason.UNKNOWN_APP), s.onPosted(posted("k", "a.b")))
        assertEquals(2, s.stats().unknownApp)
    }

    @Test
    fun `only the allowed app gets through`() {
        val s = source("good.app")
        assertTrue(s.post(raw("1", "good.app")) is Outcome.Send)
        assertEquals(Outcome.Dropped(DropReason.UNKNOWN_APP), s.post(raw("2", "evil.app")))
    }

    @Test
    fun `allow list is bounded and checks ids`() {
        val list = AppAllowList()
        repeat(NoticeLimits.MAX_ALLOWED_APPS) { list.allow("app.n$it") }
        assertTrue(assertThrows(AllowException::class.java) { list.allow("one.more") }.full)
        list.allow("app.n0")
        assertEquals(NoticeLimits.MAX_ALLOWED_APPS, list.size)
        assertTrue(list.disallow("app.n0"))
        list.allow("one.more")
        assertEquals(NoticeError.Kind.BAD_CHAR, assertThrows(AllowException::class.java) { list.allow("bad id") }.invalid?.kind)
        assertEquals(NoticeError.Kind.EMPTY, assertThrows(AllowException::class.java) { list.allow("") }.invalid?.kind)
    }

    @Test
    fun `disallowing an app withdraws what it sent and nothing else`() {
        val s = source("a.one", "b.two")
        s.post(raw("1", "a.one"))
        s.post(raw("2", "a.one"))
        s.post(raw("3", "b.two"))
        val (was, out) = s.disallowApp("a.one")
        assertTrue(was)
        assertEquals(Outcome.Send(listOf(NoticeMessage.Withdraw("1"), NoticeMessage.Withdraw("2"))), out)
        assertEquals(Outcome.Dropped(DropReason.UNKNOWN_APP), s.post(raw("4", "a.one")))
        assertEquals(Outcome.NothingToSend, s.withdraw("1"))
        assertEquals(Outcome.Send(listOf(NoticeMessage.Withdraw("3"))), s.withdraw("3"))
    }

    // ---- consent ----

    @Test
    fun `nothing is sent without the grant`() {
        val s = source("a.b", granted = false)
        assertEquals(Outcome.Dropped(DropReason.NOT_GRANTED), s.post(raw("1", "a.b")))
        assertEquals(Outcome.Dropped(DropReason.NOT_GRANTED), s.withdraw("1"))
        assertEquals(Outcome.Dropped(DropReason.NOT_GRANTED), s.onPosted(posted("k", "a.b")))
        assertEquals(3, s.stats().notGranted)
    }

    @Test
    fun `revoking forgets what was sent and keeps the allow list`() {
        val s = source("a.b")
        s.post(raw("1", "a.b"))
        s.revoke()
        assertEquals(Outcome.Dropped(DropReason.NOT_GRANTED), s.post(raw("2", "a.b")))
        s.grant()
        assertEquals(Outcome.NothingToSend, s.withdraw("1"))
        assertTrue(s.apps.isAllowed("a.b"))
        assertEquals(Outcome.NothingToSend, s.disallowApp("a.b").second)
    }

    // ---- rate limits ----

    @Test
    fun `per app rate limit applies and recovers`() {
        val s = source("a.b", "c.d")
        repeat(NoticeLimits.PER_APP_RATE_MAX) {
            now = it.toLong()
            assertTrue(s.post(raw("n$it", "a.b")) is Outcome.Send)
        }
        now = 100
        assertEquals(Outcome.Dropped(DropReason.RATE_LIMITED), s.post(raw("late", "a.b")))
        assertTrue(s.post(raw("other", "c.d")) is Outcome.Send)
        assertEquals(1, s.stats().rateLimited)
        now = NoticeLimits.RATE_WINDOW_MS + 10
        assertTrue(s.post(raw("again", "a.b")) is Outcome.Send)
    }

    @Test
    fun `global rate limit applies across apps`() {
        val names = (0..NoticeLimits.GLOBAL_RATE_MAX).map { "app.n$it" }
        val s = source(*names.toTypedArray())
        names.take(NoticeLimits.GLOBAL_RATE_MAX).forEachIndexed { i, app ->
            assertTrue(s.post(raw("n$i", app)) is Outcome.Send)
        }
        assertEquals(Outcome.Dropped(DropReason.RATE_LIMITED), s.post(raw("x", names.last())))
    }

    @Test
    fun `a rate limited notice does not use up the budget`() {
        val s = source("a.b")
        repeat(NoticeLimits.PER_APP_RATE_MAX) { s.post(raw("n$it", "a.b")) }
        now = 5_000
        repeat(50) { s.post(raw("spam", "a.b")) }
        now = NoticeLimits.RATE_WINDOW_MS
        assertTrue(s.post(raw("ok", "a.b")) is Outcome.Send)
    }

    @Test
    fun `a clock going backwards counts as no time passed`() {
        val s = source("a.b")
        now = 50_000
        repeat(NoticeLimits.PER_APP_RATE_MAX) { s.post(raw("n$it", "a.b")) }
        now = 0
        assertEquals(Outcome.Dropped(DropReason.RATE_LIMITED), s.post(raw("x", "a.b")))
    }

    // ---- replace and withdraw ----

    @Test
    fun `the same id is sent again to replace and withdrawn once`() {
        val s = source("a.b")
        assertTrue(s.post(raw("1", "a.b")) is Outcome.Send)
        val again = s.post(raw("1", "a.b").copy(body = "updated")) as Outcome.Send
        assertEquals("updated", (again.messages.single() as NoticeMessage.Post).notice.body)
        assertEquals(Outcome.Send(listOf(NoticeMessage.Withdraw("1"))), s.withdraw("1"))
        assertEquals(Outcome.NothingToSend, s.withdraw("1"))
        assertEquals(Outcome.NothingToSend, s.withdraw("never"))
    }

    @Test
    fun `only as many ids are tracked as the computer can have live`() {
        val s = source("a.b")
        val n = NoticeSource.MAX_SENT_TRACKED + 1
        for (i in 0 until n) {
            now = i * NoticeLimits.RATE_WINDOW_MS
            s.post(raw("n$i", "a.b"))
        }
        assertEquals(Outcome.NothingToSend, s.withdraw("n0"))
        assertTrue(s.withdraw("n1") is Outcome.Send)
    }

    @Test
    fun `invalid notices are counted`() {
        val s = source("a.b")
        val out = s.post(raw("bad id", "a.b")) as Outcome.Dropped
        assertEquals(DropReason.INVALID, out.reason)
        assertEquals(NoticeError(NoticeError.Kind.BAD_CHAR, NoticeField.ID), out.error)
        assertEquals(1, s.stats().invalid)
    }

    // ---- listener input ----

    @Test
    fun `a listener notification becomes a cleaned notice with a derived id`() {
        val s = source("com.chat")
        val key = "0|com.chat|7|a tag with spaces and a long tail ${"x".repeat(200)}|10123"
        val out = s.onPosted(PostedNotification(key, "com.chat", "Chat", "Al\u202Eice", null, 42, PostedNotification.Visibility.PRIVATE))
        val notice = ((out as Outcome.Send).messages.single() as NoticeMessage.Post).notice
        assertTrue(notice.id.matches(Regex("[0-9a-f]{32}")), "id is 32 hex characters")
        assertEquals("Alice", notice.title)
        assertEquals("", notice.body)
        assertEquals(42, notice.postedAtMs)
        assertEquals(Outcome.Send(listOf(NoticeMessage.Withdraw(notice.id))), s.onRemoved(key))
        assertEquals(Outcome.NothingToSend, s.onRemoved(key))
    }

    @Test
    fun `ids are stable in a session and differ across sessions`() {
        val a = NoticeIds(ByteArray(32) { 1 })
        val b = NoticeIds(ByteArray(32) { 2 })
        assertEquals(a.idFor("k"), a.idFor("k"))
        assertFalse(a.idFor("k") == a.idFor("k2"))
        assertFalse(a.idFor("k") == b.idFor("k"))
        assertFalse(NoticeIds().idFor("k") == NoticeIds().idFor("k"))
    }

    @Test
    fun `a secret notice is never sent`() {
        val s = source("a.b")
        assertEquals(Outcome.Dropped(DropReason.SECRET), s.onPosted(posted("k", "a.b", PostedNotification.Visibility.SECRET)))
        assertEquals(1, s.stats().secret)
        assertEquals(Outcome.NothingToSend, s.onRemoved("k"))
    }

    @Test
    fun `an app not allowed is turned away before its text is looked at`() {
        // Its text would be refused; the allow list answers first, so no
        // INVALID is counted for an app the person never allowed.
        val s = source()
        val bad = PostedNotification("k", "x.y", "", "\u200B", "", -1, PostedNotification.Visibility.PUBLIC)
        assertEquals(Outcome.Dropped(DropReason.UNKNOWN_APP), s.onPosted(bad))
        assertEquals(0, s.stats().invalid)
    }

    @Test
    fun `a negative post time is sent as zero`() {
        val s = source("a.b")
        val out = s.onPosted(posted("k", "a.b").copy(postTimeMs = -5)) as Outcome.Send
        assertEquals(0, (out.messages.single() as NoticeMessage.Post).notice.postedAtMs)
    }

    // ---- privacy ----

    @Test
    fun `toString never contains the text`() {
        val r = RawNotice("id-secret", "app.secret", "LABEL-SECRET", "TITLE-SECRET", "BODY-SECRET", 1)
        val s = source("app.secret")
        val p = PostedNotification("key-secret", "app.secret", "LABEL-SECRET", "TITLE-SECRET", "BODY-SECRET", 1, PostedNotification.Visibility.PUBLIC)
        val sent = s.post(r)
        val dropped = s.post(r.copy(id = "bad SECRET"))
        val strings = listOf(
            r.toString(), sanitize(r).toString(), p.toString(), sent.toString(), dropped.toString(),
            s.toString(), s.apps.toString(), NoticeMessage.Withdraw("id-secret").toString(),
            assertThrows(NoticeException::class.java) { sanitize(r.copy(id = "bad SECRET")) }.message.orEmpty(),
            assertThrows(AllowException::class.java) { s.apps.allow("bad SECRET") }.message.orEmpty(),
        )
        for (str in strings) assertFalse(str.contains("SECRET"), str)
    }
}
