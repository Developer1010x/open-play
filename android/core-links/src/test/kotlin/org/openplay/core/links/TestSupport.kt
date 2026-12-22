package org.openplay.core.links

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import java.io.File
import java.util.ArrayDeque

/**
 * Reads the shared vectors in the repository's `fixtures/links/`. The path
 * comes from the `openplay.fixtures` system property set by build.gradle.kts.
 */
object LinkFixtures {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "links").also { require(it.isDirectory) { "no fixtures/links directory at $it" } }
    }

    fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject
}

/** Cases whose name ends so may be refused by a port (fixtures/README.md). */
const val RUST_QUIRK = "_rust_quirk"

fun JsonObject.str(key: String): String = getValue(key).jsonPrimitive.content
fun JsonObject.num(key: String): Long = getValue(key).jsonPrimitive.long
fun JsonObject.bool(key: String): Boolean = getValue(key).jsonPrimitive.content.toBooleanStrict()
fun JsonObject.arr(key: String): JsonArray = getValue(key).jsonArray
fun JsonObject.obj(key: String): JsonObject = getValue(key).jsonObject
fun JsonArray.objects(): List<JsonObject> = map { it.jsonObject }

/** Bytes as the fixtures write them: hex, or `{prefix, repeat, length}` for long runs. */
fun blob(element: JsonElement): ByteArray {
    if (element is JsonPrimitive) return unhex(element.content)
    val o = element.jsonObject
    val prefix = unhex(o.str("prefix"))
    val unit = unhex(o.str("repeat"))
    val length = o.num("length").toInt()
    return prefix + ByteArray(length) { unit[it % unit.size] }
}

fun unhex(text: String): ByteArray = ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

fun hex(bytes: ByteArray): String = hexOf(bytes)

/** Grants held in a set; `stop` takes one away. */
class FakeGrants(vararg held: Pair<String, LinkAbility>) : LinkGrants {
    private val held = held.toMutableSet()
    fun grant(device: String, ability: LinkAbility) { held.add(device to ability) }
    fun stop(device: String, ability: LinkAbility) { held.remove(device to ability) }
    override fun isGranted(deviceId: String, ability: LinkAbility) = (deviceId to ability) in held
}

class FakeClock(var now: Long = 0) : LinkClock {
    override fun nowMs() = now
}

/**
 * Two ends of one in-memory data channel. A message sent on one end is queued
 * for the other and delivered by [pump], in order, so no handler runs inside
 * another. `room` limits how many messages [DataChannel.send] takes before it
 * answers BUSY (null: no limit).
 */
class MemoryChannelPair(label: String) {
    private val queue = ArrayDeque<Pair<End, ByteArray>>()
    val a = End(label)
    val b = End(label)

    inner class End(override val label: String) : DataChannel {
        private var listener: ((ByteArray) -> Unit)? = null
        var room: Int? = null
        var closed = false
        val sent = ArrayList<ByteArray>()
        private val peer get() = if (this === a) b else a

        override fun send(message: ByteArray): SendResult {
            if (closed || peer.closed) return SendResult.CLOSED
            room?.let {
                if (it == 0) return SendResult.BUSY
                room = it - 1
            }
            sent.add(message.copyOf())
            queue.addLast(peer to message.copyOf())
            return SendResult.SENT
        }

        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
            this.listener = listener
        }

        override fun close() {
            closed = true
        }

        fun deliver(message: ByteArray) {
            listener?.invoke(message)
        }
    }

    /** Delivers every queued message, and those their handlers send, until none is left. */
    fun pump(limit: Int = 1_000_000): Int {
        var n = 0
        while (queue.isNotEmpty() && n < limit) {
            val (to, message) = queue.removeFirst()
            if (!to.closed) to.deliver(message)
            n++
        }
        return n
    }
}
