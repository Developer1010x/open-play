package org.openplay.app.notices

import android.app.Notification
import android.content.pm.PackageManager
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.openplay.core.notices.PostedNotification

/**
 * Notice Sync's listener (phone build only). Runs once the person grants
 * notification access. Hands each notification to [NoticeRelay], which reads
 * its content only while a computer is connected and only for an allowed app.
 * Logs nothing.
 */
class NoticeListenerService : NotificationListenerService() {
    override fun onListenerConnected() {
        connected = this
    }

    override fun onListenerDisconnected() {
        if (connected === this) connected = null
    }

    override fun onDestroy() {
        if (connected === this) connected = null
        super.onDestroy()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        Notices.relay(this).onPosted(SbnView(sbn, packageManager))
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        Notices.relay(this).onRemoved(sbn.key)
    }

    /** Package names of the apps with a notification showing now, for the settings page. No content. */
    private fun activePackages(): Set<String> =
        try {
            activeNotifications.orEmpty().mapTo(HashSet()) { it.packageName }
        } catch (e: SecurityException) {
            emptySet()
        }

    private class SbnView(private val sbn: StatusBarNotification, private val pm: PackageManager) : NotificationView {
        override val key: String get() = sbn.key
        override val packageName: String get() = sbn.packageName
        override val postTimeMs: Long get() = sbn.postTime
        override val visibility: PostedNotification.Visibility
            get() = when (sbn.notification.visibility) {
                Notification.VISIBILITY_SECRET -> PostedNotification.Visibility.SECRET
                Notification.VISIBILITY_PRIVATE -> PostedNotification.Visibility.PRIVATE
                else -> PostedNotification.Visibility.PUBLIC
            }

        override fun title(): CharSequence? = sbn.notification.extras.getCharSequence(Notification.EXTRA_TITLE)

        override fun text(): CharSequence? =
            sbn.notification.extras.getCharSequence(Notification.EXTRA_BIG_TEXT)
                ?: sbn.notification.extras.getCharSequence(Notification.EXTRA_TEXT)

        override fun appLabel(): String = appLabel(pm, sbn.packageName)
    }

    companion object {
        @Volatile
        private var connected: NoticeListenerService? = null

        /** Packages with a notification showing, if the listener is connected; otherwise empty. */
        fun activePackages(): Set<String> = connected?.activePackages().orEmpty()

        /** The app's name as the launcher shows it, or its package name if it cannot be seen. */
        fun appLabel(pm: PackageManager, packageName: String): String =
            try {
                pm.getApplicationLabel(pm.getApplicationInfo(packageName, 0)).toString()
            } catch (e: PackageManager.NameNotFoundException) {
                packageName
            }
    }
}
