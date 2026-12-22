package org.openplay.core.crypto

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.openplay.core.protocol.RememberedSenders
import java.io.IOException
import java.nio.channels.FileChannel
import java.nio.file.FileAlreadyExistsException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.FileAttribute
import java.nio.file.attribute.PosixFilePermissions

/**
 * The receiver's remembered senders, in the file format of Rust's `PairedStore`
 * (`crates/core/openplay-crypto/src/pairing.rs`) as the Linux receiver keeps it
 * in `paired-senders.json` ([FILE_NAME]): one JSON object, the key the
 * `sender_id` without colons and in lower case, the value the remembered secret
 * in hex, keys in sorted order, no spaces. The same file works in both.
 *
 * As in Rust:
 * - a missing file is an empty store; a file that cannot be read is an error,
 *   never an empty store, so a write never erases the other devices;
 * - a file that does not parse is moved aside to `<name>.corrupt`, then
 *   `.corrupt.1` up to `.corrupt.7` (the last slot is reused), and is an error;
 * - a write goes through `<stem>.tmp`, created afresh with mode 0600, synced,
 *   then renamed over the file; the directory is created 0700;
 * - one load-modify-write at a time in this process.
 *
 * The secret is held as a `String` while the JSON is built or parsed, which
 * cannot be wiped; the arrays this class hands out and takes in are copies.
 */
class PairedSendersFile(private val path: Path) : RememberedSenders {
    override fun secret(senderId: String): ByteArray? = synchronized(LOCK) {
        load()[normaliseKey(senderId)]?.toByteArray(Charsets.US_ASCII)
    }

    override fun remember(senderId: String, secret: ByteArray) = synchronized(LOCK) {
        val all = load()
        all[normaliseKey(senderId)] = String(secret, Charsets.US_ASCII)
        write(encode(all))
    }

    /** "Forget remembered devices": every sender is asked for the code again. */
    fun forgetAll() = synchronized(LOCK) {
        Files.deleteIfExists(path)
        Unit
    }

    /** How many senders are remembered; 0 if the file cannot be read. */
    fun count(): Int = synchronized(LOCK) {
        try {
            load().size
        } catch (_: IOException) {
            0
        }
    }

    private fun load(): java.util.TreeMap<String, String> {
        val text = try {
            // Not Files.readString: Android has no such method (scripts/android-api-check).
            String(Files.readAllBytes(path), Charsets.UTF_8)
        } catch (_: NoSuchFileException) {
            return java.util.TreeMap()
        }
        return try {
            val map = java.util.TreeMap<String, String>()
            for ((key, value) in Json.parseToJsonElement(text).jsonObject) {
                val primitive = value as? JsonPrimitive
                require(primitive != null && primitive.isString) { "a remembered secret is not a string" }
                map[key] = primitive.content
            }
            map
        } catch (e: IllegalArgumentException) {
            // kotlinx's SerializationException is an IllegalArgumentException too.
            val aside = damagedCopyPath()
            try {
                Files.move(path, aside, StandardCopyOption.REPLACE_EXISTING)
            } catch (_: IOException) {
            }
            // Only the file names and the parser's class name. Not the parser's
            // exception, even as a cause: its message can quote the file, which holds secrets.
            throw IOException("Remembered devices file ${path.fileName} is damaged (${e.javaClass.simpleName}); kept as ${aside.fileName}")
        }
    }

    private fun damagedCopyPath(): Path {
        fun slot(n: Int) = path.resolveSibling(if (n == 0) "${path.fileName}.corrupt" else "${path.fileName}.corrupt.$n")
        return (0 until MAX_DAMAGED_COPIES).map(::slot).firstOrNull { !Files.exists(it) } ?: slot(MAX_DAMAGED_COPIES - 1)
    }

    private fun write(contents: String) {
        path.parent?.let { dir ->
            if (posix) {
                Files.createDirectories(dir, PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")))
            } else {
                Files.createDirectories(dir)
            }
        }
        // Rust's `path.with_extension("tmp")`: paired-senders.json → paired-senders.tmp.
        val name = path.fileName.toString()
        val temp = path.resolveSibling((if ('.' in name) name.substringBeforeLast('.') else name) + ".tmp")
        try {
            Files.delete(temp)
        } catch (_: NoSuchFileException) {
        }
        val attributes: Array<FileAttribute<*>> =
            if (posix) arrayOf(PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------"))) else emptyArray()
        try {
            Files.createFile(temp, *attributes)
        } catch (e: FileAlreadyExistsException) {
            throw IOException("${temp.fileName} appeared while writing ${path.fileName}", e)
        }
        FileChannel.open(temp, StandardOpenOption.WRITE).use { channel ->
            val bytes = java.nio.ByteBuffer.wrap(contents.toByteArray(Charsets.UTF_8))
            while (bytes.hasRemaining()) channel.write(bytes)
            channel.force(true)
        }
        Files.move(temp, path, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    }

    companion object {
        /** The Linux receiver's name for this file (`crates/apps/openplay-receiver/src/net/mod.rs`). */
        const val FILE_NAME = "paired-senders.json"

        private const val MAX_DAMAGED_COPIES = 8

        /** One writer at a time in this process, as Rust's `lock()`. */
        private val LOCK = Any()

        private val posix: Boolean get() = "posix" in FileSystems.getDefault().supportedFileAttributeViews()

        /** Rust's `normalise_key`: colons dropped, ASCII lower case. */
        internal fun normaliseKey(peer: String): String =
            buildString { peer.forEach { if (it != ':') append(if (it in 'A'..'Z') it + 32 else it) } }

        /** serde_json's `to_vec` of a `BTreeMap<String, String>`: sorted keys, no spaces. */
        internal fun encode(all: Map<String, String>): String =
            JsonObject(all.toSortedMap().mapValues { JsonPrimitive(it.value) }).toString()
    }
}
