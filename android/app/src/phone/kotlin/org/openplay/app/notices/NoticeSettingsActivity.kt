package org.openplay.app.notices

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import org.openplay.R
import org.openplay.core.notices.AllowException

/**
 * Notice Sync's settings: notification access, then one switch per app. Every
 * app is off until the person turns it on. The list is the launcher's apps,
 * the apps with a notification showing now, and the apps already allowed.
 */
class NoticeSettingsActivity : Activity() {
    private lateinit var access: TextView
    private lateinit var accessButton: Button
    private lateinit var apps: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle(R.string.notices_title)
        val pad = (16 * resources.displayMetrics.density).toInt()
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }
        column.addView(TextView(this).apply { setText(R.string.notices_explain) })
        access = TextView(this).apply { setPadding(0, pad, 0, 0) }
        column.addView(access)
        accessButton = Button(this).apply {
            setText(R.string.notices_open_access)
            setOnClickListener { startActivity(Notices.accessSettingsIntent(this@NoticeSettingsActivity)) }
        }
        column.addView(accessButton)
        column.addView(TextView(this).apply {
            setText(R.string.notices_apps_heading)
            setPadding(0, pad, 0, 0)
        })
        apps = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        column.addView(apps)
        // targetSdk 35+ draws edge to edge: keep the text clear of the status and title bars.
        setContentView(ScrollView(this).apply {
            fitsSystemWindows = true
            addView(column)
        })
    }

    override fun onResume() {
        super.onResume()
        access.setText(if (Notices.hasAccess(this)) R.string.notices_access_on else R.string.notices_access_off)
        showApps()
    }

    private fun showApps() {
        apps.removeAllViews()
        val allowed = Notices.relay(this).allowed().toSet()
        val labels = candidates(allowed).associateWith { NoticeListenerService.appLabel(packageManager, it) }
        for ((pkg, label) in labels.entries.sortedBy { it.value.lowercase() }) {
            apps.addView(Switch(this).apply {
                text = if (label == pkg) pkg else getString(R.string.notices_app_row, label, pkg)
                isChecked = pkg in allowed
                setOnCheckedChangeListener { button, on ->
                    try {
                        Notices.setAllowed(this@NoticeSettingsActivity, pkg, on)
                    } catch (e: AllowException) {
                        button.isChecked = false
                        Toast.makeText(this@NoticeSettingsActivity, R.string.notices_list_full, Toast.LENGTH_LONG).show()
                    }
                }
            })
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
