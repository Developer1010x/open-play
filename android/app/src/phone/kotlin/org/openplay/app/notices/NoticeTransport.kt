package org.openplay.app.notices

import org.openplay.core.notices.NoticeMessage

/**
 * Where Notice Sync's messages go: one session with one computer. How they
 * travel (a data channel and a message format) is not decided, and Rust's
 * `notice_sync` has no wire format yet, so the only implementation is
 * [InMemoryNoticeTransport], for tests and the debug build.
 *
 * Called on the listener's thread with [NoticeRelay]'s lock held: it must not
 * block and must not call back into the relay.
 */
fun interface NoticeTransport {
    fun send(messages: List<NoticeMessage>)
}

/** Keeps what it was given. Counts only in [toString]. */
class InMemoryNoticeTransport : NoticeTransport {
    private val received = mutableListOf<NoticeMessage>()

    @Synchronized
    override fun send(messages: List<NoticeMessage>) {
        received += messages
    }

    @Synchronized
    fun messages(): List<NoticeMessage> = received.toList()

    fun posts(): List<NoticeMessage.Post> = messages().filterIsInstance<NoticeMessage.Post>()

    fun withdrawals(): List<NoticeMessage.Withdraw> = messages().filterIsInstance<NoticeMessage.Withdraw>()

    override fun toString(): String = "InMemoryNoticeTransport(${messages().size} messages)"
}
