package org.openplay.app

import android.app.Activity
import android.view.Gravity
import android.widget.TextView
import org.openplay.BuildConfig
import org.openplay.R

/** The app name, its version and which build this is. Shared by both flavours. */
fun aboutView(activity: Activity, role: String): TextView =
    TextView(activity).apply {
        gravity = Gravity.CENTER
        textSize = 24f
        text = "${activity.getString(R.string.app_name)}\n" +
            "${BuildConfig.VERSION_NAME} ($role)"
    }
