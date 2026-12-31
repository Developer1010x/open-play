package org.openplay.app.receive

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
import android.os.Bundle

/**
 * Brings a waiting request to the person on whichever page of the app they are:
 * over any activity but the receiving one, a dialog with [RequestAlert.SHOW]
 * and [RequestAlert.DENY]. It goes by itself when the request does. "Show
 * request" opens the receiving activity, which closes the pages above it, and
 * its own prompt asks as always. Nothing here allows anything.
 *
 * Main thread only. A request that comes while no page of the app is on screen
 * is not announced: the dialog appears when one is.
 */
object RequestAlerts {
    private var registered = false

    /** The page on screen, unless it is the receiving one. */
    private var host: Activity? = null
    private var dialog: AlertDialog? = null

    /** What the last dialog was for, so that a state that repeats does not make another. */
    private var shown: Pair<Activity, RequestAlert>? = null

    /** From the receiving activity's `onCreate`; [receiving] is its class. Once per process. */
    fun register(app: Application, receiving: Class<out Activity>) {
        if (registered) return
        registered = true
        app.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                host = activity.takeUnless { receiving.isInstance(it) }
                render(receiving)
            }

            override fun onActivityStopped(activity: Activity) {
                if (host !== activity) return
                host = null
                render(receiving)
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit

            override fun onActivityResumed(activity: Activity) = Unit

            override fun onActivityPaused(activity: Activity) = Unit

            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

            override fun onActivityDestroyed(activity: Activity) = Unit
        })
        ReceiverController.observe { render(receiving) }
    }

    private fun render(receiving: Class<out Activity>) {
        val activity = host?.takeUnless { it.isFinishing || it.isDestroyed }
        val alert = RequestAlert.of(ReceiverController.state)
        val next = if (activity != null && alert != null) activity to alert else null
        if (next == shown) return
        dialog?.dismiss()
        dialog = null
        shown = next
        if (activity == null || alert == null) return
        dialog = AlertDialog.Builder(activity)
            .setTitle(RequestAlert.TITLE)
            .setMessage(alert.message)
            // Not closed by a stray touch or BACK: the request would be out of sight again.
            .setCancelable(false)
            .setPositiveButton(RequestAlert.SHOW) { _, _ ->
                activity.startActivity(
                    Intent(activity, receiving).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
                )
            }
            .setNegativeButton(RequestAlert.DENY) { _, _ ->
                ReceiverController.decide(alert.connection, alert.prompt, accept = false, remember = false)
            }
            .show()
    }
}
