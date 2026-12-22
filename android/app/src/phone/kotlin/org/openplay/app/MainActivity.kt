package org.openplay.app

import android.app.Activity
import android.os.Bundle

/**
 * The phone build. Share (MediaProjection, its foreground service and permission)
 * will live here, in org.openplay.app.share, and never in src/main or src/board.
 */
class MainActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(aboutView(this, "phone"))
    }
}
