package org.openplay.core.abilities

/**
 * One small interface per OS service an ability needs. A port of the traits in
 * `crates/abilities/openplay-abilities/src/platform/mod.rs`; the Android app
 * implements them (ClipboardManager, NotificationManager, an Intent for a
 * link, ...). Nothing here has an implementation yet, and the shapes may change
 * when the first one is written, as in Rust.
 *
 * The calls block. Make them off the main thread.
 *
 * **Privacy:** [Notice] and [InputEvent] print no content in `toString`, so a
 * stray log line cannot hold a keystroke or a notification, and
 * [ServiceException] never carries the payload.
 */

/** Why an OS service did not do what was asked. Never holds the payload. */
sealed class ServiceException(message: String) : Exception(message) {
    /** The system or the person at it said no. */
    class Refused : ServiceException("the system refused the request")

    /** The system did not answer in time. */
    class TimedOut : ServiceException("the system did not answer in time")

    /** OpenPlay refuses this input before it reaches the system. */
    class NotAllowed(reason: String) : ServiceException("not allowed: $reason")

    /** The service failed. The text comes from the system, not the payload. */
    class Failed(reason: String) : ServiceException("system service failed: $reason")
}

/**
 * Opens a link on this device (Pick Up). Only a link that passed Pick Up's
 * check (http/https, a host, no user name, no hidden characters) and a
 * person's yes may reach it.
 */
fun interface UrlOpener {
    @Throws(ServiceException::class)
    fun openUrl(url: String)
}

/** Reads and writes the clipboard text (Shared Clipboard). */
interface Clipboard {
    @Throws(ServiceException::class)
    fun readText(): String?

    @Throws(ServiceException::class)
    fun writeText(text: String)
}

/** Shows a notification from the other device (Notice Sync). */
fun interface Notifier {
    @Throws(ServiceException::class)
    fun notify(notice: Notice)
}

/** Plays keyboard and mouse events into this device (touch control, Remote View). */
fun interface InputInjector {
    @Throws(ServiceException::class)
    fun inject(event: InputEvent)
}

/** Takes input events from this device to send to the other. Null means capture has ended. */
fun interface InputCapture {
    @Throws(ServiceException::class)
    fun nextEvent(): InputEvent?
}

/** Adds a screen that only the other device shows (Second Screen). */
interface VirtualDisplay {
    @Throws(ServiceException::class)
    fun create(width: Int, height: Int): DisplayId

    @Throws(ServiceException::class)
    fun remove(id: DisplayId)
}

/** Names a display made by a [VirtualDisplay]. */
@JvmInline
value class DisplayId(val value: Long)

/** A notification to show. */
class Notice(val title: String, val body: String) {
    override fun equals(other: Any?): Boolean = other is Notice && other.title == title && other.body == body

    override fun hashCode(): Int = 31 * title.hashCode() + body.hashCode()

    override fun toString(): String = "Notice { .. }"
}

/** One keyboard or mouse event. Key codes are Linux evdev codes, as in Rust. */
sealed interface InputEvent {
    /** A keyboard key went down ([pressed]) or up. */
    class Key(val code: Int, val pressed: Boolean) : InputEvent {
        override fun equals(other: Any?) = other is Key && other.code == code && other.pressed == pressed
        override fun hashCode() = 31 * code + pressed.hashCode()
        override fun toString() = "Key { .. }"
    }

    /** The pointer moved by [dx], [dy]. */
    class PointerMotion(val dx: Double, val dy: Double) : InputEvent {
        override fun equals(other: Any?) = other is PointerMotion && other.dx == dx && other.dy == dy
        override fun hashCode() = 31 * dx.hashCode() + dy.hashCode()
        override fun toString() = "PointerMotion { .. }"
    }

    /** A mouse button went down ([pressed]) or up. */
    class Button(val code: Int, val pressed: Boolean) : InputEvent {
        override fun equals(other: Any?) = other is Button && other.code == code && other.pressed == pressed
        override fun hashCode() = 31 * code + pressed.hashCode()
        override fun toString() = "Button { .. }"
    }

    /** A scroll by [dx], [dy]. */
    class Scroll(val dx: Double, val dy: Double) : InputEvent {
        override fun equals(other: Any?) = other is Scroll && other.dx == dx && other.dy == dy
        override fun hashCode() = 31 * dx.hashCode() + dy.hashCode()
        override fun toString() = "Scroll { .. }"
    }
}
