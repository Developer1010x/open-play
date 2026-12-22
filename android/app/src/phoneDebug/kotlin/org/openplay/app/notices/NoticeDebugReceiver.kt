package org.openplay.app.notices

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/**
 * Debug build only: lets a test over adb stand in for a connected computer.
 *
 * - `NOTICES_ATTACH`: attach a fresh [InMemoryNoticeTransport] (a session starts).
 * - `NOTICES_DETACH`: end it.
 * - `NOTICES_REPORT` (optional `--es expect <package>`): log counts only — what
 *   reached the transport, split into notices from `expect` and from any other
 *   app, and the relay's drop counters. Never a title, text, id or app name.
 * - `NOTICES_ALLOW --es app <package>`: put one app on the allow list (as the
 *   settings page would), for an emulator test of Notice Sync over a share.
 * - `NOTICES_POST_TEST` / `NOTICES_CANCEL_TEST`: post (or take down) three test
 *   notifications from this app, with made-up marker words: a public one
 *   (PLAINNOTE), a private one whose public version says PUBVER and whose
 *   private text says PRIVTEXT, and a secret one (SECRETTEXT). The computer
 *   should show PLAINNOTE and PUBVER only.
 */
class NoticeDebugReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val relay = Notices.relay(context)
        when (intent.action) {
            ACTION_ATTACH -> {
                transport = InMemoryNoticeTransport().also { relay.attach(it) }
                Log.i(TAG, "attached an in-memory transport")
            }
            ACTION_DETACH -> {
                relay.detach()
                Log.i(TAG, "detached")
            }
            ACTION_ALLOW -> {
                val app = intent.getStringExtra("app") ?: return
                Notices.setAllowed(context, app, true)
                Log.i(TAG, "allowed one app")
            }
            ACTION_POST_TEST -> postTests(context)
            ACTION_CANCEL_TEST -> {
                val nm = context.getSystemService(NotificationManager::class.java)
                TEST_IDS.forEach { nm.cancel(it) }
                Log.i(TAG, "test notifications cancelled")
            }
            ACTION_REPORT -> {
                val expect = intent.getStringExtra("expect")
                val posts = transport?.posts().orEmpty()
                val fromExpected = posts.count { it.notice.appId == expect }
                val c = relay.counts()
                Log.i(
                    TAG,
                    "report: transport posts=${posts.size} (from expected app=$fromExpected, " +
                        "from other apps=${posts.size - fromExpected}) " +
                        "withdrawals=${transport?.withdrawals()?.size ?: 0} | relay attached=${c.attached} " +
                        "allowedApps=${c.allowedApps} notRead=${c.notRead} postsSent=${c.postsSent} " +
                        "withdrawalsSent=${c.withdrawalsSent} unknownApp=${c.unknownApp} secret=${c.secret} " +
                        "invalid=${c.invalid} rateLimited=${c.rateLimited} notGranted=${c.notGranted}",
                )
            }
        }
    }

    private fun postTests(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(TEST_CHANNEL, "Notice Sync test", NotificationManager.IMPORTANCE_DEFAULT))
        fun base(title: String, text: String) = Notification.Builder(context, TEST_CHANNEL)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(title)
            .setContentText(text)
        nm.notify(TEST_IDS[0], base("PLAINNOTE title", "PLAINNOTE body").setVisibility(Notification.VISIBILITY_PUBLIC).build())
        nm.notify(
            TEST_IDS[1],
            base("PRIVTEXT title", "PRIVTEXT body")
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(base("PUBVER title", "PUBVER body").build())
                .build(),
        )
        nm.notify(TEST_IDS[2], base("SECRETTEXT title", "SECRETTEXT body").setVisibility(Notification.VISIBILITY_SECRET).build())
        Log.i(TAG, "three test notifications posted")
    }

    companion object {
        private const val TAG = "OpenPlayNotices"
        const val ACTION_ALLOW = "org.openplay.debug.NOTICES_ALLOW"
        const val ACTION_POST_TEST = "org.openplay.debug.NOTICES_POST_TEST"
        const val ACTION_CANCEL_TEST = "org.openplay.debug.NOTICES_CANCEL_TEST"
        private const val TEST_CHANNEL = "notice_sync_test"
        private val TEST_IDS = listOf(7301, 7302, 7303)
        const val ACTION_ATTACH = "org.openplay.debug.NOTICES_ATTACH"
        const val ACTION_DETACH = "org.openplay.debug.NOTICES_DETACH"
        const val ACTION_REPORT = "org.openplay.debug.NOTICES_REPORT"

        @Volatile
        private var transport: InMemoryNoticeTransport? = null
    }
}
