package org.openplay.core.notices

import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * A notification as an Android listener reports it, reduced to what Notice Sync
 * may use. Plain fields so this module needs no Android class: the app fills it
 * from `StatusBarNotification` (`key`, `packageName`, `postTime`) and the
 * notification's extras, `visibility` and `publicVersion`. `toString` shows
 * lengths only.
 */
data class PostedNotification(
    /** `StatusBarNotification.key`. Never sent: [NoticeIds] turns it into the id. */
    val key: String,
    val packageName: String,
    /** The app's name as the launcher shows it. */
    val appLabel: String,
    val title: String?,
    val text: String?,
    val postTimeMs: Long,
    val visibility: Visibility,
    /**
     * The title and text of `Notification.publicVersion`, the redacted form the
     * app made for a locked screen; null when it has none. For a
     * [Visibility.PRIVATE] notification only this is ever sent.
     */
    val publicVersion: PublicVersion? = null,
) {
    /** `Notification.visibility`. */
    enum class Visibility { PUBLIC, PRIVATE, SECRET }

    /** The public version's text. `toString` shows lengths only. */
    data class PublicVersion(val title: String?, val text: String?) {
        override fun toString(): String = "PublicVersion(title_len=${title?.length ?: 0}, text_len=${text?.length ?: 0})"
    }

    override fun toString(): String =
        "PostedNotification(title_len=${title?.length ?: 0}, text_len=${text?.length ?: 0}, ..)"
}

/** What the phone sends (`NoticeMessage`, sync.rs), as [NoticeWire] messages on the `notices` channel. */
sealed class NoticeMessage {
    /** Show this, or replace the notice with the same id. */
    class Post(val notice: Notice) : NoticeMessage() {
        override fun toString(): String = "Post($notice)"
    }

    /** The notice was dismissed on the phone: take it down on the computer. */
    class Withdraw(val id: String) : NoticeMessage() {
        override fun equals(other: Any?): Boolean = other is Withdraw && id == other.id
        override fun hashCode(): Int = id.hashCode()
        override fun toString(): String = "Withdraw(id_len=${id.length})"
    }
}

/** Why nothing was sent. Each has a counter in [NoticeSource.Stats]. */
enum class DropReason {
    /** `Ability::Notices` is not granted for this session. */
    NOT_GRANTED,

    /** The notice breaks a rule of [sanitize]; see [Outcome.Dropped.error]. */
    INVALID,

    /** The app is not on the allow list. */
    UNKNOWN_APP,
    RATE_LIMITED,

    /** Phone only: the app marked the notice secret (`VISIBILITY_SECRET`). */
    SECRET,

    /** Phone only: a `VISIBILITY_PRIVATE` notice with no public version. */
    PRIVATE_NO_PUBLIC_VERSION,
}

/** What one call decided. */
sealed class Outcome {
    /** Send these, in order. */
    data class Send(val messages: List<NoticeMessage>) : Outcome()

    /** Nothing is sent. [reason] names the check that stopped it; [error] is the broken rule, when there is one. */
    data class Dropped(val reason: DropReason, val error: NoticeError? = null) : Outcome()

    /** A dismissal of a notice that was never sent, or no longer tracked. */
    object NothingToSend : Outcome() {
        override fun toString(): String = "NothingToSend"
    }
}

/**
 * Turns a listener's `key` into a notice id. A key holds the package name and
 * the app's own tag, so it can be longer than [NoticeLimits.MAX_ID_CHARS] or hold
 * a space, which the computer refuses; it also says more than it should. The id
 * is the first 128 bits of HMAC-SHA256(session key, key) in hex: 32 characters,
 * stable for one session so a replace and a dismissal reach the same notice,
 * unlinkable across sessions.
 */
class NoticeIds(sessionKey: ByteArray = ByteArray(32).also { SecureRandom().nextBytes(it) }) {
    private val mac = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(sessionKey.copyOf(), "HmacSHA256")) }

    /** The id sent in place of this listener key, made as the class comment says. */
    fun idFor(key: String): String =
        synchronized(mac) { mac.doFinal(key.toByteArray(Charsets.UTF_8)) }
            .copyOf(16).joinToString("") { "%02x".format(it) }
}

/**
 * Notice Sync on the phone, for one session with one computer. The same checks,
 * in the same order, as `NoticeSync::handle` on the computer (sync.rs): the
 * grant, the notice's shape, the allow list, the rate limits; so the phone does
 * not send what the computer would drop, and nothing at all for an app the
 * person did not allow. Not thread safe; call it from one thread.
 *
 * It writes no log and holds no text beyond the call: only the ids it sent
 * (with their app), so that a dismissal can be passed on.
 *
 * @param clock milliseconds; any monotonic clock. Going backwards counts as no
 *   time passed, as Rust's `Millis::since`.
 */
class NoticeSource(
    private val clock: () -> Long,
    private val ids: NoticeIds = NoticeIds(),
) {
    /** Counts only; never text. */
    data class Stats(
        var notGranted: Long = 0,
        var invalid: Long = 0,
        var unknownApp: Long = 0,
        var rateLimited: Long = 0,
        var secret: Long = 0,
        var privateNoPublicVersion: Long = 0,
    )

    val apps = AppAllowList()
    private var granted = false
    private val global = Window()
    private val perApp = HashMap<String, Window>()

    /** Id → app id of notices sent and not withdrawn, oldest first. */
    private val sent = LinkedHashMap<String, String>()
    private val stats = Stats()

    /** A copy of the counters. */
    fun stats(): Stats = stats.copy()

    /** The computer granted `Ability::Notices` for this session. */
    fun grant() {
        granted = true
    }

    /**
     * The grant was stopped or the session ended: forget the rate windows and
     * what was sent (the computer takes everything down itself). The allow
     * list stays; it is the person's setting.
     */
    fun revoke() {
        granted = false
        global.clear()
        perApp.clear()
        sent.clear()
    }

    /** Allow one app. @throws AllowException */
    fun allowApp(appId: String) = apps.allow(appId)

    /**
     * Stop allowing an app. Every notice of it that was sent is withdrawn on
     * the computer: send [Outcome.Send] messages if [granted].
     */
    fun disallowApp(appId: String): Pair<Boolean, Outcome> {
        perApp.remove(appId)
        val gone = sent.filterValues { it == appId }.keys.toList()
        gone.forEach { sent.remove(it) }
        val was = apps.disallow(appId)
        val outcome = if (granted && gone.isNotEmpty()) {
            Outcome.Send(gone.map { NoticeMessage.Withdraw(it) })
        } else {
            Outcome.NothingToSend
        }
        return was to outcome
    }

    /**
     * The listener saw a notification posted or updated. An app not on the
     * list is turned away before its text is read; a secret one is never sent;
     * a private one is sent only as its public version, and not at all if it
     * has none.
     */
    fun onPosted(n: PostedNotification): Outcome {
        if (!granted) return drop(DropReason.NOT_GRANTED)
        if (!apps.isAllowed(n.packageName)) return drop(DropReason.UNKNOWN_APP)
        val (title, text) = when (n.visibility) {
            PostedNotification.Visibility.SECRET -> return drop(DropReason.SECRET)
            PostedNotification.Visibility.PRIVATE -> {
                val pv = n.publicVersion ?: return drop(DropReason.PRIVATE_NO_PUBLIC_VERSION)
                pv.title to pv.text
            }
            PostedNotification.Visibility.PUBLIC -> n.title to n.text
        }
        val raw = RawNotice(
            id = ids.idFor(n.key),
            appId = n.packageName,
            appLabel = n.appLabel,
            title = title ?: "",
            body = text ?: "",
            postedAtMs = n.postTimeMs.coerceAtLeast(0),
        )
        return post(raw)
    }

    /** The listener saw a notification removed. */
    fun onRemoved(key: String): Outcome = withdraw(ids.idFor(key))

    /** `NoticeSync::handle` for a post, on [clock]. */
    fun post(raw: RawNotice): Outcome {
        if (!granted) return drop(DropReason.NOT_GRANTED)
        val notice = try {
            sanitize(raw)
        } catch (e: NoticeException) {
            stats.invalid++
            return Outcome.Dropped(DropReason.INVALID, e.error)
        }
        if (!apps.isAllowed(notice.appId)) return drop(DropReason.UNKNOWN_APP)
        val now = clock()
        val app = perApp.getOrPut(notice.appId) { Window() }
        val appOk = app.hasRoom(now, NoticeLimits.RATE_WINDOW_MS, NoticeLimits.PER_APP_RATE_MAX)
        val globalOk = global.hasRoom(now, NoticeLimits.RATE_WINDOW_MS, NoticeLimits.GLOBAL_RATE_MAX)
        if (!(appOk && globalOk)) {
            perApp.entries.removeIf { (id, w) -> !apps.isAllowed(id) || w.isIdle(now, NoticeLimits.RATE_WINDOW_MS) }
            return drop(DropReason.RATE_LIMITED)
        }
        global.record(now)
        app.record(now)
        track(notice)
        return Outcome.Send(listOf(NoticeMessage.Post(notice)))
    }

    /**
     * A dismissal by id. Not rate limited and needs no allow-list entry, as on
     * the computer; sent only for an id this session sent.
     */
    fun withdraw(id: String): Outcome {
        if (!granted) return drop(DropReason.NOT_GRANTED)
        if (sent.remove(id) == null) return Outcome.NothingToSend
        return Outcome.Send(listOf(NoticeMessage.Withdraw(id)))
    }

    /**
     * Remember as many ids as the computer can have live: shown plus queued.
     * Past that the oldest is forgotten, and dismissing it sends nothing.
     */
    private fun track(notice: Notice) {
        sent.remove(notice.id)
        if (sent.size >= MAX_SENT_TRACKED) sent.remove(sent.keys.first())
        sent[notice.id] = notice.appId
    }

    private fun drop(reason: DropReason): Outcome {
        when (reason) {
            DropReason.NOT_GRANTED -> stats.notGranted++
            DropReason.INVALID -> stats.invalid++
            DropReason.UNKNOWN_APP -> stats.unknownApp++
            DropReason.RATE_LIMITED -> stats.rateLimited++
            DropReason.SECRET -> stats.secret++
            DropReason.PRIVATE_NO_PUBLIC_VERSION -> stats.privateNoPublicVersion++
        }
        return Outcome.Dropped(reason)
    }

    /** Counts only: ids and app ids say what a person uses. */
    override fun toString(): String =
        "NoticeSource(granted=$granted, allowed_apps=${apps.size}, sent=${sent.size}, stats=$stats)"

    companion object {
        const val MAX_SENT_TRACKED = NoticeLimits.MAX_SHOWN_TRACKED + NoticeLimits.MAX_QUEUE
    }
}

/** A sliding window of recent times (rate.rs). */
internal class Window {
    private val times = ArrayDeque<Long>()

    private fun prune(now: Long, windowMs: Long) {
        while (times.isNotEmpty() && since(now, times.first()) >= windowMs) times.removeFirst()
    }

    /** Whether one more would fit. Does not count it. */
    fun hasRoom(now: Long, windowMs: Long, max: Int): Boolean {
        prune(now, windowMs)
        return times.size < max
    }

    fun record(now: Long) {
        times.addLast(now)
    }

    fun isIdle(now: Long, windowMs: Long): Boolean {
        prune(now, windowMs)
        return times.isEmpty()
    }

    fun clear() = times.clear()

    /** `Millis::since`: zero if the clock went backwards. */
    private fun since(now: Long, earlier: Long): Long = if (now > earlier) now - earlier else 0
}
