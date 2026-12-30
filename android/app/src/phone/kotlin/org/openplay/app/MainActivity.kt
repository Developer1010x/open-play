package org.openplay.app

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import org.openplay.app.airplay.AirPlayActivity
import org.openplay.app.receive.ReceiverActivityHelper
import org.openplay.app.notices.NoticeMenu
import org.openplay.app.reach.ReachActivity
import org.openplay.app.share.ShareActivity
import org.openplay.R

/**
 * The phone build: receives, and shares its screen ("Share screen":
 * MediaProjection, its foreground service and permission live in
 * org.openplay.app.share, never in src/main or src/board).
 */
class MainActivity : Activity() {
    private val receiver = ReceiverActivityHelper(
        this,
        "phone",
        listOf(
            R.string.airplay_title to { AirPlayActivity.open(this) },
            R.string.share_title to { startActivity(Intent(this, ShareActivity::class.java)) },
            R.string.notices_title to { NoticeMenu.open(this) },
        ),
        // Receiving through a relay (#200) is the phone's only; the board has no page for it.
        openReach = { startActivity(Intent(this, ReachActivity::class.java)) },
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
