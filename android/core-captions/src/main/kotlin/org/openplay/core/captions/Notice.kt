package org.openplay.core.captions

/**
 * Why captions are not on. The text is fixed, never holds what was said, and
 * avoids the words kept for a cast that is over ("ended", "failed", "stopped",
 * "error"), as on the desktop receiver.
 */
enum class Notice(val text: String) {
    NO_SOUND("This cast has no sound to caption"),
    NEEDS_NEWER_ANDROID("Captions need Android 13 or newer"),
    NO_ON_DEVICE_RECOGNITION("Captions need on-device speech recognition on this phone"),
    RECOGNITION_PROBLEM("Captions are off: speech recognition did not work"),
}

/** Whether captions for a cast are off, starting or on; given to [CaptionsDisplay.show]. */
enum class Phase { OFF, STARTING, ON }
