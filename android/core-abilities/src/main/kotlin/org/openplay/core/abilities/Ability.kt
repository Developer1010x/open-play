package org.openplay.core.abilities

import org.openplay.core.protocol.AbilityMessage

/**
 * One thing a paired device may be allowed to do. Each one is asked for and
 * granted on its own: allowing a cast never turns on typing or the clipboard.
 *
 * A port of `crates/abilities/openplay-abilities/src/ability.rs`. [wire] is
 * Rust's serde name and part of the wire format, so it never changes;
 * `fixtures/abilities/abilities.json` pins it on both sides. The declaration
 * order is Rust's too: grants are listed in it.
 */
enum class Ability(val wire: String) {
    CAST("cast"),
    AUDIO("audio"),
    SECOND_SCREEN("second_screen"),
    INPUT("input"),
    CLIPBOARD("clipboard"),
    FILES("files"),
    LINK("link"),
    NOTICES("notices"),
    CAMERA("camera"),
    REMOTE_VIEW("remote_view"),
    ;

    /**
     * Whether a grant may outlive the session. Only the low-risk abilities:
     * opening a link, and files (each transfer still asks). Never input or
     * remote view: those let the other device act as the user.
     */
    val allowsAlways: Boolean
        get() = this == LINK || this == FILES

    /** The end of the prompt sentence: "<device> wants to <this>". */
    val promptText: String
        get() = when (this) {
            CAST -> "show its screen here"
            AUDIO -> "play sound here"
            SECOND_SCREEN -> "use this screen as a second screen"
            INPUT ->
                "use its keyboard and mouse to control this computer. It will be able to do anything you can do here"
            CLIPBOARD -> "share your clipboard"
            FILES -> "send you files"
            LINK -> "open links here"
            NOTICES -> "show its notifications here"
            CAMERA -> "use this device's camera"
            REMOTE_VIEW -> "see and control this screen"
        }

    companion object {
        /**
         * The ability with this wire name, or null. Exact match only, as serde:
         * `"Cast"`, `"remote-view"` and `"files "` are not abilities. A null is
         * a name from a newer peer, answered `deny`/`unsupported`
         * ([AbilityMessage.unsupportedReply]).
         */
        fun fromWire(name: String): Ability? = entries.firstOrNull { it.wire == name }
    }
}

/** The ability an [AbilityMessage] is about, or null for one this build does not know. */
val AbilityMessage.ability: Ability? get() = Ability.fromWire(kind)

/** How long a grant lasts. */
enum class Scope(val wire: String) {
    /** Until the session with that device ends. The default. */
    SESSION("session"),

    /**
     * Until it is stopped or the device is forgotten. Only for abilities where
     * [Ability.allowsAlways] is true, and only for a remembered device.
     */
    ALWAYS("always"),
    ;

    companion object {
        val DEFAULT = SESSION

        fun fromWire(name: String): Scope? = entries.firstOrNull { it.wire == name }
    }
}
