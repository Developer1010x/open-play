package org.openplay.app

import android.app.Activity
import android.os.Bundle
import org.openplay.app.airplay.AirPlayActivity
import org.openplay.app.receive.ReceiverActivityHelper
import org.openplay.app.notices.NoticeMenu
import org.openplay.R

/**
 * The phone build: receives now; Share (MediaProjection, its foreground service
 * and permission) will live in org.openplay.app.share, and never in src/main or
 * src/board.
 */
class MainActivity : Activity() {
    private val receiver = ReceiverActivityHelper(
        this,
        "phone",
        listOf(
            R.string.airplay_title to { AirPlayActivity.open(this) },
            R.string.notices_title to { NoticeMenu.open(this) },
        ),
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        receiver.onCreate()
    }

    override fun onStart() {
        super.onStart()
        receiver.onStart()
    }

    override fun onStop() {
        receiver.onStop()
        super.onStop()
    }

    override fun onDestroy() {
        receiver.onDestroy()
        super.onDestroy()
    }

}
