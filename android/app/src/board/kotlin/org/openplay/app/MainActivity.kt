package org.openplay.app

import android.app.Activity
import android.os.Bundle
import org.openplay.app.receive.ReceiverActivityHelper

/**
 * The board build: receive only. It must never gain a capture permission, a
 * foreground service, MediaProjection or Share code (verifyBoard*NoCapture).
 */
class MainActivity : Activity() {
    private val receiver = ReceiverActivityHelper(this, "board")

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
