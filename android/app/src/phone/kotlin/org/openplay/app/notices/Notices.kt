package org.openplay.app.notices

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.app.NotificationManager

/**
 * The process's one [NoticeRelay], and the allow list's storage: a string set
 * in app-private SharedPreferences (MODE_PRIVATE; the app has no backup, so it
 * never leaves the phone). Empty by default.
 */
object Notices {
    private const val PREFS = "notice_sync"
    private const val KEY_ALLOWED = "allowed_apps"

    @Volatile
    private var relay: NoticeRelay? = null

    /** The relay, made on first use with the saved allow list. */
    fun relay(context: Context): NoticeRelay =
        relay ?: synchronized(this) {
            relay ?: NoticeRelay(
                clock = { SystemClock.elapsedRealtime() },
                initialAllowList = prefs(context).getStringSet(KEY_ALLOWED, emptySet()).orEmpty(),
            ).also { relay = it }
        }

    /** Allow or stop allowing [appId], and save the list. @throws org.openplay.core.notices.AllowException */
    fun setAllowed(context: Context, appId: String, allowed: Boolean) {
        val r = relay(context)
        if (allowed) r.allowApp(appId) else r.disallowApp(appId)
        prefs(context).edit().putStringSet(KEY_ALLOWED, r.allowed().toSet()).apply()
    }

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** The component name of [NoticeListenerService], by which the system settings know it. */
    fun listenerComponent(context: Context) = ComponentName(context, NoticeListenerService::class.java)

    /** Whether the person gave this app notification access in the system settings. */
    fun hasAccess(context: Context): Boolean {
        val component = listenerComponent(context)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            return context.getSystemService(NotificationManager::class.java)
                .isNotificationListenerAccessGranted(component)
        }
        val enabled = Settings.Secure.getString(context.contentResolver, "enabled_notification_listeners").orEmpty()
        return enabled.split(':').any { ComponentName.unflattenFromString(it) == component }
    }

    /** The system page where the person grants notification access, at this app's entry where possible. */
    fun accessSettingsIntent(context: Context): Intent =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS).putExtra(
                Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME,
                listenerComponent(context).flattenToString(),
            )
        } else {
            Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)
        }
}
