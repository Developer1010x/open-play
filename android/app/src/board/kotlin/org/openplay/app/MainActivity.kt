package org.openplay.app

import android.app.Activity
import android.os.Bundle
import org.openplay.R
import org.openplay.app.airplay.AirPlayActivity
import org.openplay.app.receive.ReceiverActivityHelper

/**
 * The board build: receive only. It must never gain a capture permission, a
 * foreground service, MediaProjection or Share code (verifyBoard*NoCapture).
 */
class MainActivity : Activity() {
    private val receiver = ReceiverActivityHelper(
        this,
        "board",
        listOf(R.string.airplay_title to { AirPlayActivity.open(this) }),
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
