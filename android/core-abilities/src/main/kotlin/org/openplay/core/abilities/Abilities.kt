package org.openplay.core.abilities

import org.openplay.core.protocol.RememberedSenders
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.checkName

/**
 * Grants and the ability consent prompt. A port of
 * `crates/abilities/openplay-abilities/src/grants.rs`; the decision table in
 * `fixtures/abilities/grants.json` is replayed against both.
 *
 * - One prompt at a time; a second request while it is open gets
 *   [RequestError.Busy] and never replaces it.
 * - The name on the prompt is checked with the receiver's rule, [checkName],
 *   and shown as given.
 * - Nothing is granted until a person answers; there is no timeout that
 *   accepts.
 *
 * Pairing (Allow, then the code) happens before any of this, in the gate.
 * Nothing here logs.
 */

/** Permission for one paired device to use one ability. */
data class Grant(val deviceId: String, val ability: Ability, val scope: Scope)

/**
 * Names one prompt, so an answer meant for one prompt can never be applied to
 * another. Only [Abilities] makes them.
 */
@ConsistentCopyVisibility
data class PromptId internal constructor(private val value: Long)

/** The question on screen: "<display name> wants to <ability>". Only [Abilities] makes them. */
@ConsistentCopyVisibility
data class ConsentPrompt internal constructor(
    val id: PromptId,
    val deviceId: String,
    /** As the device gave it. It passed [checkName]. */
    val displayName: String,
    val ability: Ability,
    val scope: Scope,
) {
    /**
     * The sentence for the prompt, e.g. "Laptop wants to show its screen here".
     * For [Ability.INPUT] the name is marked as the sender's own word, because
     * that ability lets the other device act as the user.
     */
    val text: String
        get() {
            val mark = if (ability == Ability.INPUT) " (name chosen by the sender)" else ""
            return "$displayName$mark wants to ${ability.promptText}"
        }
}

/** Why a request got no prompt. */
sealed interface RequestError {
    /** Another prompt is on screen. It is never replaced. */
    data object Busy : RequestError

    /** The display name or device id breaks [checkName]; [reason] is Rust's text. */
    data class Invalid(val reason: String) : RequestError

    /** "Always" was asked for an ability that only allows this session. */
    data class AlwaysNotOffered(val ability: Ability) : RequestError

    /** "Always" was asked by a device that is not remembered. */
    data object NotRemembered : RequestError

    /** The device already has this ability. */
    data object AlreadyGranted : RequestError
}

/** What [Abilities.request] did: opened a prompt, or refused with a reason. */
sealed interface RequestResult {
    /** A prompt is open: show it and wait for a person's answer. */
    data class Prompted(val prompt: ConsentPrompt) : RequestResult

    /** No prompt was opened; [error] says why. */
    data class Refused(val error: RequestError) : RequestResult
}

/** What an answer to a prompt did. */
sealed interface Outcome {
    /** Allowed. Tell the device. */
    data class Granted(val grant: Grant) : Outcome

    /** Denied. Tell the device. */
    data class Denied(val deviceId: String, val ability: Ability) : Outcome

    /** The answer was for a prompt that is no longer on screen. Nothing changed. */
    data object Stale : Outcome
}

/**
 * Whether a device is remembered (paired with a saved secret). Rust asks
 * `PairedStore::secret(id).is_some()`. Only a remembered device may be granted
 * "always".
 */
fun interface RememberedDevices {
    fun isRemembered(deviceId: String): Boolean

    companion object {
        /**
         * Over the gate's store: remembered when a secret is saved. The copy the
         * store returns is wiped at once; a throw reads as not remembered, as a
         * read error does in Rust.
         */
        fun of(store: RememberedSenders): RememberedDevices = RememberedDevices { id ->
            val secret = try {
                store.secret(id)
            } catch (_: Exception) {
                null
            }
            secret?.fill(0)
            secret != null
        }
    }
}

/**
 * The grants of this device and the one open prompt.
 *
 * The app owns one, next to its remembered-device store, and calls [request]
 * when a device asks, shows [prompt], passes the person's answer to [decide],
 * checks [isGranted] before acting on any ability data, and calls [stop] (Stop
 * on either side), [endSession] and [forgetDevice] as those happen.
 *
 * Not thread-safe, like the Rust type behind a lock: call it from one thread
 * (the one that runs the gate).
 */
class Abilities(private val remembered: RememberedDevices) {
    // Insertion order does not matter: [grants] sorts as Rust's BTreeMap does.
    private val grantMap = HashMap<Pair<String, Ability>, Scope>()
    private var open: ConsentPrompt? = null
    private var nextPrompt = 0L

    /**
     * A device asks for an ability. On [RequestResult.Prompted] the prompt is
     * open and must be shown; nothing is granted yet. The checks run in Rust's
     * order: name, device id, "always", already granted, then busy.
     */
    fun request(deviceId: String, displayName: String, ability: Ability, scope: Scope): RequestResult {
        try {
            checkName("display_name", displayName)
            checkName("device_id", deviceId)
        } catch (e: ValidationException) {
            return RequestResult.Refused(RequestError.Invalid(e.message.orEmpty()))
        }
        if (scope == Scope.ALWAYS) {
            if (!ability.allowsAlways) return RequestResult.Refused(RequestError.AlwaysNotOffered(ability))
            if (!remembered.isRemembered(deviceId)) return RequestResult.Refused(RequestError.NotRemembered)
        }
        if (isGranted(deviceId, ability)) return RequestResult.Refused(RequestError.AlreadyGranted)
        if (open != null) return RequestResult.Refused(RequestError.Busy)
        nextPrompt += 1
        val prompt = ConsentPrompt(PromptId(nextPrompt), deviceId, displayName, ability, scope)
        open = prompt
        return RequestResult.Prompted(prompt)
    }

    /** The prompt on screen, if any. */
    val prompt: ConsentPrompt? get() = open

    /**
     * The person's answer to prompt [id]. Allow grants exactly what the prompt
     * showed. An "always" request whose device was forgotten while the prompt
     * was open is granted for this session only: never more than was shown.
     */
    fun decide(id: PromptId, allow: Boolean): Outcome {
        val prompt = open?.takeIf { it.id == id } ?: return Outcome.Stale
        open = null
        if (!allow) return Outcome.Denied(prompt.deviceId, prompt.ability)
        val scope =
            if (prompt.scope == Scope.ALWAYS && remembered.isRemembered(prompt.deviceId)) Scope.ALWAYS else Scope.SESSION
        grantMap[prompt.deviceId to prompt.ability] = scope
        return Outcome.Granted(Grant(prompt.deviceId, prompt.ability, scope))
    }

    /**
     * The device that asked went away: its prompt is removed, so it cannot
     * leave everyone else stuck on Busy. Returns whether one was removed.
     */
    fun withdraw(deviceId: String): Boolean {
        if (open?.deviceId == deviceId) {
            open = null
            return true
        }
        return false
    }

    /** Whether [deviceId] may use [ability] now. Check this before acting on anything for an ability. */
    fun isGranted(deviceId: String, ability: Ability): Boolean = (deviceId to ability) in grantMap

    /** Stop, pressed on either device: the grant is gone, whatever its scope. Returns whether there was one. */
    fun stop(deviceId: String, ability: Ability): Boolean = grantMap.remove(deviceId to ability) != null

    /** The session with [deviceId] ended: its session grants and its prompt go. "Always" grants stay. */
    fun endSession(deviceId: String) {
        grantMap.entries.removeIf { (key, scope) -> key.first == deviceId && scope != Scope.ALWAYS }
        withdraw(deviceId)
    }

    /** The device was forgotten: every grant it had, "always" included, and its prompt go. */
    fun forgetDevice(deviceId: String) {
        grantMap.keys.removeIf { it.first == deviceId }
        withdraw(deviceId)
    }

    /**
     * Every grant, for a settings page, in Rust's order: by device id (compared
     * as UTF-8 bytes, as Rust's `String` is), then by [Ability] declaration order.
     */
    val grants: List<Grant>
        get() = grantMap.entries
            .map { (key, scope) -> Grant(key.first, key.second, scope) }
            .sortedWith(compareBy(Utf8Order) { g: Grant -> g.deviceId }.thenBy { it.ability.ordinal })

    private object Utf8Order : Comparator<String> {
        override fun compare(a: String, b: String): Int {
            val x = a.toByteArray(Charsets.UTF_8)
            val y = b.toByteArray(Charsets.UTF_8)
            // Not Arrays.compareUnsigned: Android has it only from API 33.
            for (i in 0 until minOf(x.size, y.size)) {
                val c = (x[i].toInt() and 0xFF) - (y[i].toInt() and 0xFF)
                if (c != 0) return c
            }
            return x.size - y.size
        }
    }
}
