package org.openplay.app.receive

import android.app.Activity
import android.view.WindowManager

/**
 * What both builds' `MainActivity` do to receive: start the receiver, show its
 * pages, keep the screen on while they are up, and stop the receiver when the
 * activity finishes (not on a rotation).
 */
/**
 * [extras] are buttons (a string resource and an action) that a flavour adds to
 * the waiting page, such as the phone's Notice Sync. The theme has no action
 * bar, so an options menu would never show. [openReach] is the phone's way to the
 * Reach page; the board gives none.
 */
class ReceiverActivityHelper(
    private val activity: Activity,
    private val role: String,
    private val extras: List<Pair<Int, () -> Unit>> = emptyList(),
    private val openReach: (() -> Unit)? = null,
) {
    // Made in onCreate: the activity has no resources before that.
    private val screen by lazy { ReceiverScreen(activity, role, extras, openReach) }

    /** From the activity's `onCreate`: keeps the screen on, shows the receiver's pages and starts the receiver. */
    fun onCreate() {
        activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        activity.setContentView(screen.view)
        ReceiverController.start(activity)
        // A request must reach the person on the other pages too.
        RequestAlerts.register(activity.application, activity.javaClass)
    }

    /** From `onStart`: the pages follow the receiver's state from now on. */
    fun onStart() {
        screen.attach()
        ReceiverController.observe(screen.listener)
    }

    /**
     * From `onStop`: the pages stop following the state and let go of the video
     * view. Unless this is a rotation, the receiving page is no longer shown, so
     * Reach goes off: nobody can see its ID or a prompt. A relayed cast already
     * on screen carries on.
     */
    fun onStop() {
        ReceiverController.unobserve(screen.listener)
        screen.detach()
        if (!activity.isChangingConfigurations) ReceiverController.reachOff()
    }

    /** From `onDestroy`: stops the receiver when the activity is finishing, not on a rotation. */
    fun onDestroy() {
        if (activity.isFinishing) ReceiverController.stop()
    }
}
