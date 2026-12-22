package org.openplay.app

import android.app.Activity
import android.os.Bundle

/**
 * The board build: receive only. It must never gain a capture permission, a
 * foreground service, MediaProjection or Share code (verifyBoard*NoCapture).
 */
class MainActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(aboutView(this, "board"))
    }
}
