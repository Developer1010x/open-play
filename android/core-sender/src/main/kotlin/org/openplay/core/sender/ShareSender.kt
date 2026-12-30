package org.openplay.core.sender

import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.PROTOCOL_VERSION
import org.openplay.core.protocol.Resolution
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName
import org.openplay.core.protocol.isHiddenOrMisleading
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption

/** What a share offers the receiver. */
data class ShareOffer(
    /** The user's name for this phone; cleaned by [SenderName.sanitise] before it is sent. */
    val displayName: String,
    /** "Share phone sound": Opus is offered only when this is on. Off by default. */
    val withSound: Boolean = false,
    /** The capture size, when known. A guessed size would be a false claim to the receiver. */
    val size: Resolution? = null,
    val framerate: UInt = 30u,
)

/** What [ShareSender.open] gives. */
sealed interface OpenResult {
    /** A connection on which the receiver has accepted, after it proved itself. */
    class Open(val connection: SignalingConnection, val accepted: Admission.Accepted) : OpenResult

    /** Busy, or the link dropped: the caller may retry, which asks Allow again. */
    data class NotNow(val reason: String) : OpenResult
}

/**
 * Connect, ask, wait for Allow and the proof: `start_openplay_cast` up to the
 * media (`casting/openplay/session.rs` and `mod.rs`). One call is one Allow; a
 * reconnect is a new call, so Allow is asked again, never an old accept replayed.
 */
class ShareSender(
    private val pairing: SenderPairing,
    /** This install's id (`sender-id`); [InstallId.loadOrCreate]. */
    private val installId: String,
    private val remembered: RememberedReceivers? = null,
    private val log: (String) -> Unit = {},
    /** [SignalingConnection.connect]; tests put in one that needs no relay. */
    private val connect: (ReceiverTarget, (String) -> Unit) -> SignalingConnection = SignalingConnection::connect,
) {
    /**
     * @return the open share, or [OpenResult.NotNow].
     * @throws ShareRefused for anything that must not be retried.
     * @throws IOException when no address answered.
     */
    fun open(target: ReceiverTarget, offer: ShareOffer, control: ShareControl): OpenResult {
        control.status(SenderHandshake.STATUS_CONNECTING)
        val connection = connect(target, log)
        // Through a relay nothing remembered is used and nothing is remembered.
        val store = remembered.takeUnless { target is ReceiverTarget.Reach }
        var handedOver = false
        try {
            val fingerprint = connection.fingerprint
            val secret = store?.secret(fingerprint)
            val request = SignalingMessage.SessionRequest(
                senderId = pairing.senderIdFor(installId, fingerprint),
                displayName = SenderName.sanitise(offer.displayName),
                protocolVersion = PROTOCOL_VERSION,
                capabilities = capabilities(offer),
                paired = secret != null,
            )
            if (!connection.send(request)) return OpenResult.NotNow("Receiver closed the connection")
            control.status(SenderHandshake.STATUS_AWAITING_CONSENT)
            val admission = SenderHandshake(pairing, fingerprint, secret, store, control, log).waitForAccept(connection)
            secret?.fill(0)
            return when (admission) {
                is Admission.NotNow -> OpenResult.NotNow(admission.reason)
                is Admission.Accepted -> {
                    handedOver = true
                    OpenResult.Open(connection, admission)
                }
            }
        } finally {
            if (!handedOver) connection.close()
        }
    }

    companion object {
        /** H.264 only (the receiver gate refuses anything else); Opus only with sound on. */
        fun capabilities(offer: ShareOffer) = Capabilities(
            videoCodecs = listOf("h264"),
            audioCodecs = if (offer.withSound) listOf("opus") else emptyList(),
            maxResolution = offer.size,
            maxFramerate = offer.framerate,
            supportsCursor = false,
        )
    }
}

/** `sanitise_display_name` (casting/openplay/identity.rs). */
object SenderName {
    const val FALLBACK = "OpenPlay Phone"

    /**
     * Drops every character the receiver would refuse as hidden or misleading,
     * keeps at most 64 characters, and falls back to [FALLBACK] when nothing
     * visible is left, so a badly set name shortens instead of failing the share.
     * The result always passes `checkName`.
     */
    fun sanitise(name: String): String {
        val out = StringBuilder()
        var n = 0
        val it = name.codePoints().filter { !isHiddenOrMisleading(it) && it !in 0xD800..0xDFFF }.iterator()
        while (it.hasNext() && n < Names.MAX_NAME) {
            out.appendCodePoint(it.nextInt())
            n++
        }
        val cleaned = out.toString()
        return try {
            checkName("display_name", cleaned)
            cleaned
        } catch (_: ValidationException) {
            FALLBACK
        }
    }
}

/** The random id of this install (`sender_id` in identity.rs): `openplay-` and 32 hex digits, made once. */
object InstallId {
    /**
     * Reads the id saved at [path], or makes one and saves it there. If saving fails the new id is still returned.
     */
    fun loadOrCreate(path: Path, pairing: SenderPairing): String {
        try {
            val saved = String(Files.readAllBytes(path), Charsets.UTF_8).trim()
            if (saved.isNotEmpty()) return saved
        } catch (_: IOException) {
        }
        val id = "openplay-" + pairing.randomHex().take(32)
        try {
            path.parent?.let { Files.createDirectories(it) }
            val tmp = path.resolveSibling("${path.fileName}.tmp")
            Files.write(tmp, id.toByteArray(Charsets.UTF_8))
            Files.move(tmp, path, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } catch (_: IOException) {
            // As in Rust: the share still works, the receiver just cannot remember us.
        }
        return id
    }
}
