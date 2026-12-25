package org.openplay.app.receive.links

import java.io.IOException
import java.io.OutputStream
import java.nio.channels.Channels
import java.nio.channels.FileChannel
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.PosixFilePermissions
import java.security.SecureRandom
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.files.FileSink
import org.openplay.core.links.files.SanitizedName
import org.openplay.core.links.files.SinkException
import org.openplay.core.links.files.TransferId
import org.openplay.core.links.files.sanitizeFileName

/**
 * core-links' `DirectorySink`, for one transfer's own folder in app-private
 * storage on Android. The rules are the same (a file is written as a hidden
 * `.openplay-<run>-<id>-<index>.part`, 0600, and gets its name only once the
 * `Receiver` verified it; never over anything; a sent folder is a new folder;
 * links are never followed), with two differences that Android needs:
 *
 * - **Install is a rename, not a hard link.** An app's SELinux domain may not
 *   create hard links in its own data (Android 10 and later), so
 *   `DirectorySink.install` fails there with "disk": on the emulator (API 36)
 *   `Files.createLink` threw `AccessDeniedException`. The rename goes to a name chosen free a moment before. That
 *   check-then-rename would race another writer in a shared folder, but this
 *   folder is private to the app and made new for each transfer, so no one else
 *   writes in it; and the files are only copied out to Downloads afterwards,
 *   never over a file there ([ReceivedFiles]).
 * - The temporary file is made 0600 without asking for a `FileStore`.
 *
 * Failures are [SinkException]s with fixed text (the `Receiver` turns them into
 * `fail: disk`); [log] gets the step and the exception's class, never a name.
 */
class StagingSink(base: Path, private val log: (String) -> Unit = {}) : FileSink {
    private class Dir(val path: Path) : FileSink.Folder {
        override fun toString() = "Folder { .. }"
    }

    override val base: FileSink.Folder = Dir(base)

    override fun createFolderRoot(name: String): FileSink.Folder {
        val clean = sanitized(name)
        val parent = dir(base)
        for (n in 0 until MAX_TRIES) {
            val path = parent.resolve(if (n == 0) clean else "$clean ($n)")
            try {
                return Dir(Files.createDirectory(path))
            } catch (_: FileAlreadyExistsException) {
                continue
            } catch (e: IOException) {
                throw failed("folder", e)
            }
        }
        throw SinkException("no free name was found")
    }

    override fun ensureSubdir(parent: FileSink.Folder, name: String): FileSink.Folder {
        val path = dir(parent).resolve(sanitized(name))
        try {
            Files.createDirectory(path)
        } catch (_: FileAlreadyExistsException) {
            if (!Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) throw SinkException("the folder is not a usable directory")
        } catch (e: IOException) {
            throw failed("subfolder", e)
        }
        return Dir(path)
    }

    override fun createTemp(folder: FileSink.Folder, id: TransferId, index: Int): FileSink.PartFile {
        val parent = dir(folder)
        val path = parent.resolve(".openplay-%08x-%d-%d.part".format(RUN_MARK, id.value, index))
        val channel = try {
            FileChannel.open(path, setOf(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE), OWNER_ONLY)
        } catch (e: IOException) {
            throw failed("temporary file", e)
        } catch (e: UnsupportedOperationException) {
            throw failed("temporary file", e)
        }
        return Part(parent, path, channel)
    }

    private inner class Part(private val folder: Path, private val path: Path, private val channel: FileChannel) : FileSink.PartFile {
        private val out: OutputStream = Channels.newOutputStream(channel)

        override fun write(bytes: ByteArray) {
            try {
                out.write(bytes)
            } catch (e: IOException) {
                throw failed("write", e)
            }
        }

        override fun install(name: String) {
            try {
                channel.force(true)
                channel.close()
            } catch (e: IOException) {
                throw failed("flush", e)
            }
            val clean = sanitized(name)
            repeat(100) {
                val dest = DirectorySink.chooseDestination(folder, clean)
                try {
                    // No REPLACE_EXISTING: Java refuses a name that exists.
                    Files.move(path, dest)
                    return
                } catch (_: FileAlreadyExistsException) {
                    return@repeat
                } catch (e: IOException) {
                    throw failed("install", e)
                }
            }
            throw SinkException("no free name was found")
        }

        override fun delete() {
            try {
                channel.close()
            } catch (_: IOException) {
                // Best effort; the file is removed next.
            }
            try {
                Files.deleteIfExists(path)
            } catch (_: IOException) {
                // The transfer is ending anyway; clean-up at the next start removes it.
            }
        }

        override fun toString() = "PartFile { .. }"
    }

    private fun dir(folder: FileSink.Folder): Path {
        val path = (folder as? Dir)?.path ?: throw SinkException("not a folder of this sink")
        if (!Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) throw SinkException("the folder is not a usable directory")
        return path
    }

    private fun failed(step: String, e: Exception): SinkException {
        log("quick send: $step failed (${e.javaClass.simpleName})")
        return SinkException("the $step could not be made or written")
    }

    override fun toString() = "StagingSink { .. }"

    private companion object {
        const val MAX_TRIES = 10_000

        /** Differs between runs, so a half file of a killed run never has a new one's name (dest.rs `run_mark`). */
        val RUN_MARK: Int = SecureRandom().nextInt()

        val OWNER_ONLY = PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------"))

        fun sanitized(name: String): String = when (val n = sanitizeFileName(name)) {
            is SanitizedName.Ok -> n.name
            is SanitizedName.Refused -> throw SinkException(n.error.message)
        }
    }
}
