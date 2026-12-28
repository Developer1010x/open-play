package org.openplay.app.notices

import org.openplay.core.links.DataChannel
import org.openplay.core.notices.AllowException
import org.openplay.core.notices.AppAllowList
import org.openplay.core.notices.NoticeChannel
import org.openplay.core.notices.NoticeMessage
import org.openplay.core.notices.NoticeSource
import org.openplay.core.notices.Outcome

/**
 * Joins the listener, the person's allow list and the session's transport.
 * While no transport is attached nothing is read and nothing is sent. Attaching
 * one starts a fresh [NoticeSource] (new ids, empty rate windows) with the
 * allow list copied in and the grant given; detaching revokes it.
 *
 * During a share, once the computer granted Notices, the share attaches the
 * `notices` data channel with [attachChannel]; the debug build can attach an
 * [InMemoryNoticeTransport] instead.
 *
 * Thread safe: every call takes one lock. It logs nothing and keeps no text.
 */
class NoticeRelay(
    private val clock: () -> Long,
    initialAllowList: Collection<String> = emptyList(),
) {
    /** Counts only; never text, ids or app ids. */
    data class Counts(
        val attached: Boolean,
        val allowedApps: Int,
        /** Notifications whose content was never read (no session, or app not allowed). */
        val notRead: Long,
        val postsSent: Long,
        val withdrawalsSent: Long,
        val notGranted: Long,
        val invalid: Long,
        val unknownApp: Long,
        val rateLimited: Long,
        val secret: Long,
    )

    private class Session(val source: NoticeSource, val transport: NoticeTransport)

    private val lock = Any()
    private val allowList = restoreAllowList(initialAllowList)
    private var session: Session? = null
    private var notRead = 0L
    private var postsSent = 0L
    private var withdrawalsSent = 0L

    /** Whether a notification of [packageName] may be read now. */
    fun mayRead(packageName: String): Boolean = synchronized(lock) {
        session != null && allowList.isAllowed(packageName)
    }

    /** Start a session: everything an allowed app posts from now on goes to [transport]. */
    fun attach(transport: NoticeTransport) = synchronized(lock) {
        session?.source?.revoke()
        val source = NoticeSource(clock)
        allowList.toList().forEach { source.allowApp(it) }
        source.grant()
        session = Session(source, transport)
    }

    /**
     * Start a session on the `notices` data channel the computer granted:
     * [NoticeChannel] carries what the source decides. [onClosed] runs (under
     * this lock; it must only hand off) if the channel closes under us.
     */
    fun attachChannel(channel: DataChannel, onClosed: () -> Unit) = synchronized(lock) {
        session?.let { end(it) }
        val source = NoticeSource(clock)
        allowList.toList().forEach { source.allowApp(it) }
        source.grant()
        session = Session(source, ChannelTransport(NoticeChannel(channel, source, onClosed)))
    }

    /** Sends what waited for a busy channel. Call on a timer while a channel is attached. */
    fun flushChannel() = synchronized(lock) {
        (session?.transport as? ChannelTransport)?.channel?.flush()
    }

    /** End the session. Nothing more is read or sent; an attached channel closes. */
    fun detach() = synchronized(lock) {
        session?.let { end(it) }
        session = null
    }

    private fun end(s: Session) {
        s.source.revoke()
        (s.transport as? ChannelTransport)?.channel?.close()
    }

    /** A copy of the allow list: the app ids the person allowed. */
    fun allowed(): List<String> = synchronized(lock) { allowList.toList() }

    /** Allow one app. @throws AllowException */
    fun allowApp(appId: String) = synchronized(lock) {
        allowList.allow(appId)
        session?.source?.allowApp(appId)
    }

    /** Stop allowing an app; what it sent this session is withdrawn on the computer. */
    fun disallowApp(appId: String): Boolean = synchronized(lock) {
        val was = allowList.disallow(appId)
        session?.let { s -> deliver(s, s.source.disallowApp(appId).second) }
        was
    }

    /** The listener saw a notification posted or updated. */
    fun onPosted(view: NotificationView) = synchronized(lock) {
        val s = session
        val posted = readNotification(view) { pkg -> s != null && allowList.isAllowed(pkg) }
        if (s == null || posted == null) {
            notRead++
            return@synchronized
        }
        deliver(s, s.source.onPosted(posted))
    }

    /** The listener saw a notification removed. */
    fun onRemoved(key: String) = synchronized(lock) {
        val s = session ?: return@synchronized
        deliver(s, s.source.onRemoved(key))
    }

    /** The relay's counters now: what was sent, what was not read, and what core-notices dropped. */
    fun counts(): Counts = synchronized(lock) {
        val st = session?.source?.stats()
        Counts(
            attached = session != null,
            allowedApps = allowList.size,
            notRead = notRead,
            postsSent = postsSent,
            withdrawalsSent = withdrawalsSent,
            notGranted = st?.notGranted ?: 0,
            invalid = st?.invalid ?: 0,
            unknownApp = st?.unknownApp ?: 0,
            rateLimited = st?.rateLimited ?: 0,
            secret = st?.secret ?: 0,
        )
    }

    /** A [NoticeTransport] over the `notices` channel. Called under the relay's lock. */
    private class ChannelTransport(val channel: NoticeChannel) : NoticeTransport {
        override fun send(messages: List<NoticeMessage>) {
            channel.deliver(Outcome.Send(messages))
        }
    }

    private fun deliver(s: Session, outcome: Outcome) {
        if (outcome !is Outcome.Send) return
        outcome.messages.forEach {
            when (it) {
                is NoticeMessage.Post -> postsSent++
                is NoticeMessage.Withdraw -> withdrawalsSent++
            }
        }
        s.transport.send(outcome.messages)
    }

    override fun toString(): String = "NoticeRelay(${counts()})"
}

/**
 * Rebuilds the allow list from what was saved, under core-notices' rules: an
 * entry that is not a valid app id is skipped, and at most
 * `NoticeLimits.MAX_ALLOWED_APPS` are kept (in sorted order), so a damaged or
 * edited file can never allow more than the person could.
 */
fun restoreAllowList(saved: Collection<String>): AppAllowList {
    val list = AppAllowList()
    // distinct().sorted() gives a List: iterating a SortedSet compiles to
    // SortedSet.iterator(), which android-api-check reports as API 35.
    for (app in saved.distinct().sorted()) {
        try {
            list.allow(app)
        } catch (e: AllowException) {
            if (e.full) break
        }
    }
    return list
}
