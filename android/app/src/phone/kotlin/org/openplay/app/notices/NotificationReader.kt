package org.openplay.app.notices

import org.openplay.core.notices.PostedNotification

/**
 * One posted notification, with its content behind calls so that nothing is
 * read before the app is checked. [NoticeListenerService] implements it over a
 * `StatusBarNotification`; tests use a fake that counts the reads.
 */
interface NotificationView {
    val key: String
    val packageName: String
    val postTimeMs: Long
    val visibility: PostedNotification.Visibility

    /** The notification's title. Calling it reads content. */
    fun title(): CharSequence?

    /** The notification's text. Calling it reads content. */
    fun text(): CharSequence?

    /** The name of the app that posted it, as the person knows it. */
    fun appLabel(): String

    /**
     * The title and text of `Notification.publicVersion`, the form the app
     * made for a locked screen, or null when it has none. Read only for a
     * private notification of an allowed app.
     */
    fun publicVersion(): PostedNotification.PublicVersion? = null
}

/**
 * Turns a notification into core-notices' [PostedNotification], or null if
 * [mayRead] says no for its app. The app is checked first, from the package
 * name alone: the title, text and label of an app that is not allowed (or of
 * any app while no computer is connected) are never read. A secret notice is
 * passed on without its text, so `NoticeSource` counts it and sends nothing.
 * A private one carries its public version, the only part `NoticeSource`
 * sends (none, and it sends nothing).
 */
fun readNotification(view: NotificationView, mayRead: (String) -> Boolean): PostedNotification? {
    val pkg = view.packageName
    if (!mayRead(pkg)) return null
    if (view.visibility == PostedNotification.Visibility.SECRET) {
        return PostedNotification(view.key, pkg, pkg, null, null, view.postTimeMs, view.visibility)
    }
    return PostedNotification(
        key = view.key,
        packageName = pkg,
        appLabel = view.appLabel(),
        title = view.title()?.toString(),
        text = view.text()?.toString(),
        postTimeMs = view.postTimeMs,
        visibility = view.visibility,
        publicVersion = if (view.visibility == PostedNotification.Visibility.PRIVATE) view.publicVersion() else null,
    )
}
