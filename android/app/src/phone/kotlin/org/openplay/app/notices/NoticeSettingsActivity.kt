package org.openplay.app.notices

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import org.openplay.R
import org.openplay.app.ui.ButtonStyle
import org.openplay.app.ui.Kit
import org.openplay.app.ui.TextStyle
import org.openplay.core.notices.AllowException

/**
 * Notice Sync's settings: notification access, then one switch per app. Every
 * app is off until the person turns it on. The list is the launcher's apps,
 * the apps with a notification showing now, and the apps already allowed.
 */
class NoticeSettingsActivity : Activity() {
    private lateinit var kit: Kit
    private lateinit var access: TextView
    private lateinit var apps: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle(R.string.notices_title)
        kit = Kit(this)
        val column = kit.column()
        column.addView(kit.header(this, getString(R.string.notices_title)))
        val card = kit.card()
        card.addView(kit.label(TextStyle.BODY, getString(R.string.notices_explain)))
        access = kit.label(TextStyle.BODY)
        kit.put(card, access)
        kit.put(card, kit.button(getString(R.string.notices_open_access), ButtonStyle.PRIMARY) {
            startActivity(Notices.accessSettingsIntent(this))
        })
        kit.put(column, card, 16)
        apps = kit.card()
        kit.put(column, apps, 16)
        setContentView(kit.page(column))
    }

    override fun onResume() {
        super.onResume()
        access.setText(if (Notices.hasAccess(this)) R.string.notices_access_on else R.string.notices_access_off)
        showApps()
    }

    /** The names come from every app's own resources: slow on an old device, so not on the main thread. */
    private fun showApps() {
        val asked = ++round
        Thread({
            val allowed = Notices.relay(this).allowed().toSet()
            val rows = candidates(allowed).map { it to NoticeListenerService.appLabel(packageManager, it) }.sortedBy { it.second.lowercase() }
            runOnUiThread { if (asked == round && !isDestroyed) showRows(rows, allowed) }
        }, "notice-apps").start()
    }

    private var round = 0

    private fun showRows(rows: List<Pair<String, String>>, allowed: Set<String>) {
        apps.removeAllViews()
        apps.addView(kit.label(TextStyle.SECTION, getString(R.string.notices_apps_heading)))
        for ((pkg, label) in rows) {
            kit.put(
                apps,
                kit.switch(if (label == pkg) pkg else getString(R.string.notices_app_row, label, pkg)).apply {
                    isChecked = pkg in allowed
                    setOnCheckedChangeListener { button, on ->
                        try {
                            Notices.setAllowed(this@NoticeSettingsActivity, pkg, on)
                        } catch (e: AllowException) {
                            button.isChecked = false
                            Toast.makeText(this@NoticeSettingsActivity, R.string.notices_list_full, Toast.LENGTH_LONG).show()
                        }
                    }
                },
                4,
            )
        }
    }

    private fun candidates(allowed: Set<String>): Set<String> {
        val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        @Suppress("DEPRECATION")
        val launchable = packageManager.queryIntentActivities(launcher, PackageManager.MATCH_ALL)
            .mapTo(HashSet()) { it.activityInfo.packageName }
        return (launchable + NoticeListenerService.activePackages() + allowed) - packageName
    }
}

/** Opens Notice Sync's settings; a button on the phone's waiting page. */
object NoticeMenu {
    fun open(activity: Activity) {
        activity.startActivity(Intent(activity, NoticeSettingsActivity::class.java))
    }
}
