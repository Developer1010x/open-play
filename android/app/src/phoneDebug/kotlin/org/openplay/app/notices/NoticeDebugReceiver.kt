package org.openplay.app.notices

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

    companion object {
        private const val TAG = "OpenPlayNotices"
        const val ACTION_ATTACH = "org.openplay.debug.NOTICES_ATTACH"
        const val ACTION_DETACH = "org.openplay.debug.NOTICES_DETACH"
        const val ACTION_REPORT = "org.openplay.debug.NOTICES_REPORT"

        @Volatile
        private var transport: InMemoryNoticeTransport? = null
    }
}
