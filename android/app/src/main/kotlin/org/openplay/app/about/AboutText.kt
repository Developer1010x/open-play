package org.openplay.app.about

import org.openplay.core.reach.ReachWording

/**
 * The words of "About OpenPlay", for a person who has not used it before.
 *
 * Every line says what this build does, so the board (which never shares its
 * screen) and the phone read differently. A claim here must match "Project
 * status" in CLAUDE.md: what was never tried says so. A paragraph is at most
 * three short sentences (`AboutTextTest`).
 */
object AboutText {
    /** The button on the main screen and the page's title. */
    const val TITLE = "About OpenPlay"

    class Section(val heading: String, val paragraphs: List<String>)

    const val WHAT = "What OpenPlay is"
    const val HOW = "How it works"
    const val WAYS = "Ways to connect"
    const val FEATURES = "What this app can do"
    const val RUNS_ON = "What OpenPlay runs on"
    const val SAFETY = "Your safety"
    const val VERSION = "Version and licence"

    /**
     * The page of the phone build ([phone]) or the board build. [version] is the
     * app's version name; [filesSavedIn] is where this device puts received
     * files, the same words as the question about files uses.
     */
    fun sections(phone: Boolean, version: String, filesSavedIn: String): List<Section> = listOf(
        Section(WHAT, what(phone)),
        Section(HOW, how()),
        Section(WAYS, ways(phone)),
        Section(FEATURES, features(phone, filesSavedIn)),
        Section(RUNS_ON, runsOn()),
        Section(SAFETY, safety(phone)),
        Section(VERSION, version(phone, version)),
    )

    private fun what(phone: Boolean) = listOf(
        "OpenPlay shares screens, sound, files, links and the clipboard between your own devices on the same network.",
        if (phone) {
            "This phone app can receive from a computer, and it can share this phone's screen to a computer."
        } else {
            "This board app only receives: a computer shows its screen here."
        },
        "OpenPlay has no server of its own, and nothing goes through a server unless Reach is turned on. " +
            "What is sent between OpenPlay devices is encrypted.",
    )

    private fun how() = listOf(
        "1) While this app is open, this device shows itself on your network under its name.",
        "2) On the computer, open OpenPlay, pick this device and start sharing.",
        "3) Press Allow here.",
        "4) The first time, type the 6-digit code shown here on the computer. " +
            "If you tick \"Remember this device\", it skips the code next time, but never Allow.",
    )

    private fun ways(phone: Boolean) = listOfNotNull(
        "Same Wi-Fi: the computer finds this device by itself and lists it.",
        "By address: if it is not listed, add it on the computer with the address shown on this app's main screen.",
        "Over a VPN such as Tailscale: put both on the same VPN and add this device by its VPN address. " +
            "The list does not find devices across a VPN, and this has not yet been confirmed with this app.",
        if (phone) {
            "Reach (EXPERIMENTAL, off by default): press \"${ReachWording.RECEIVER_SWITCH}\" for a one-time ID to type on the computer. " +
                "It needs a relay server of your own, and has never been tried between two networks."
        } else {
            "Reach, which connects through a relay with an ID (EXPERIMENTAL), is not offered by this board app."
        },
        "iPhone, iPad or Mac: open \"Receive from Apple devices\" here, then choose Screen Mirroring on the Apple device. " +
            "Press Allow here, then type the 4-digit code shown here on the Apple device.",
        "Apple mirroring shows the picture only, with no sound yet. " +
            "It has been tried with one Apple device on one Android tablet.",
        if (phone) {
            "From this phone to a computer: press \"Share screen\", then pick a computer, type its address or use a Reach ID. " +
                "The computer must press Allow."
        } else {
            null
        },
    )

    private fun features(phone: Boolean, filesSavedIn: String): List<String> {
        val receiving = listOf(
            "Receive a cast: a computer's screen, full screen, from one computer at a time. " +
                "The computer's sound plays too when it sends it.",
            "Second Screen: this device is an extra screen for a Linux computer with GNOME, or a Mac (experimental). " +
                "Turn it on at the computer.",
            "Quick Send: during a cast to this device, the computer can send files here, and you accept each transfer. " +
                "Files go to $filesSavedIn.",
            "Shared Clipboard: during a cast to this device, the computer's copied text can come here. " +
                "Press \"Send clipboard\" to send this device's text back.",
            if (phone) {
                "Pick Up: during a cast, send web links between the computer and this phone. " +
                    "A link opens here only if you press Open."
            } else {
                "Pick Up: during a cast, the computer can send web links here. A link opens only if you press Open."
            },
            "Quick Send, Shared Clipboard and Pick Up are new: not all of them have been confirmed on a real device.",
            "Live captions: \"Turn captions on\" during a cast with sound, on Android 13 or newer. " +
                "Never tried with real speech yet.",
        )
        if (!phone) return receiving
        return receiving + listOf(
            "Share screen: shows this phone's screen on a computer running OpenPlay, with the phone's sound if you choose (Android 10 or newer).",
            "Control the computer: while sharing, use this phone as its touchpad and keyboard. " +
                "A Mac needs the Accessibility permission first, and Windows has never been tried.",
            "Camera Link: while sharing, press \"Use as webcam\" to use this phone's camera on a Linux computer.",
            "Notice Sync: while sharing, sends the computer notifications from the apps you choose. None are chosen at first.",
            "Pick Up while sharing: send web links to the computer and get them back. Not yet confirmed on a real device.",
            "Quick Send and Shared Clipboard are not offered while this phone shares its screen.",
        )
    }

    private fun runsOn() = listOf(
        "This app: Android 8.0 or newer. It has been tried on one tablet and on emulators, never on a phone.",
        "Computers: Linux, macOS on Apple Silicon, and Windows 10 or 11. " +
            "The Windows version is new and has not been run by many people.",
        "OpenPlay is in beta: not everything has been tried between real devices.",
    )

    private fun safety(phone: Boolean) = listOfNotNull(
        "Nothing from a computer is shown, saved or opened on this device until you allow it here. No timeout ever accepts.",
        if (phone) {
            "When you share from this phone, a person at the computer must press Allow there. " +
                "Control the computer, Camera Link and Notice Sync each ask there too."
        } else {
            null
        },
        "The name on a question is chosen by the sender. Allow only a device you know.",
        "\"Forget remembered devices\" on the main screen makes every computer type the code again.",
    )

    private fun version(phone: Boolean, version: String) = listOf(
        "OpenPlay $version (${if (phone) "phone" else "board"}).",
        "Free software under the GNU General Public License, version 3 or later.",
        "Report a problem in the Issues page of github.com/Developer1010x/open-play. " +
            "For a security problem, contact the maintainer through their GitHub profile instead.",
    )
}
