package org.openplay.core.links.files

import java.io.IOException
import java.io.OutputStream
import java.nio.channels.Channels
import java.nio.channels.FileChannel
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.BasicFileAttributes
import java.nio.file.attribute.PosixFilePermissions

/**
 * Where received files go. The [Receiver] calls it only after the rules
 * allowed each step, and only with names [sanitizeFileName] accepted. Every
 * failure is an [IOException]; the Receiver turns it into `fail: disk`.
 *
 * [DirectorySink] is the one for a plain folder (dest.rs). On Android the app
 * may write one over MediaStore or the Storage Access Framework instead; it
 * must keep the same rules: never overwrite, never leave the base folder, a
 * received folder is always a new folder, and a file gets its real name only
 * once it is verified.
 */
interface FileSink {
    /** A folder of this sink. */
    interface Folder

    /** A temporary file of one file in progress. */
    interface PartFile {
        fun write(bytes: ByteArray)

        /** Flushes to disk and moves it into [folder] under [name], or `name (1)`... never over anything. */
        fun install(name: String)

        /** Removes the temporary file. Never throws. */
        fun delete()
    }

    /** The folder a file sent by itself goes in. */
    val base: Folder

    /** A NEW folder directly inside [base]: `name`, or `name (1)`... if taken. Never an existing one. */
    fun createFolderRoot(name: String): Folder

    /** The folder [name] directly inside [parent], made now or earlier in this transfer. A link is refused. */
    fun ensureSubdir(parent: Folder, name: String): Folder

    /** A new hidden temporary file in [folder] for file [index] of transfer [id]. */
    fun createTemp(folder: Folder, id: TransferId, index: Int): PartFile
}

/** Why a [DirectorySink] call failed. The message is fixed text: never a name or a path. */
class SinkException(message: String) : IOException(message)

/**
 * A [FileSink] over a folder on this file system: the port of
 * quick_send/dest.rs. Links below the base are never followed; a name taken
 * by anything, a dangling link included, is taken. Install is a hard link to
 * the free name (which fails if the name exists) and then removes the temp
 * name; it never falls back to a replacing rename.
 */
class DirectorySink(base: Path) : FileSink {
    private class Dir(val path: Path) : FileSink.Folder {
        override fun toString() = "Folder { .. }"
    }

    override val base: FileSink.Folder = Dir(base)

    override fun createFolderRoot(name: String): FileSink.Folder {
        val clean = sanitizedOrThrow(name)
        val real = realDir(dir(base))
        for (n in 0 until MAX_TRIES) {
            // A folder name has no extension to keep: "v1.2" becomes "v1.2 (1)".
            val path = real.resolve(if (n == 0) clean else "$clean ($n)")
            try {
                Files.createDirectory(path)
                return Dir(path)
            } catch (_: FileAlreadyExistsException) {
                continue
            } catch (_: IOException) {
                throw SinkException("the folder could not be made")
            }
        }
        throw SinkException("no free name was found")
    }

    override fun ensureSubdir(parent: FileSink.Folder, name: String): FileSink.Folder {
        val clean = sanitizedOrThrow(name)
        val path = realDir(dir(parent)).resolve(clean)
        try {
            Files.createDirectory(path)
        } catch (_: FileAlreadyExistsException) {
            // The link itself is looked at: a link to a folder is not a folder.
            if (!Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) throw SinkException("the folder is not a usable directory")
        } catch (_: IOException) {
            throw SinkException("the folder could not be made")
        }
        return Dir(path)
    }

    override fun createTemp(folder: FileSink.Folder, id: TransferId, index: Int): FileSink.PartFile {
        val real = realDir(dir(folder))
        val path = real.resolve(".openplay-%08x-%d-%d.part".format(RUN_MARK, id.value, index))
        val channel = try {
            val options = setOf(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE)
            if (Files.getFileStore(real).supportsFileAttributeView("posix")) {
                FileChannel.open(path, options, PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")))
            } else {
                FileChannel.open(path, options)
            }
        } catch (_: IOException) {
            throw SinkException("the temporary file could not be made")
        }
        return Part(real, path, channel)
    }

    private inner class Part(private val folder: Path, private val path: Path, private val channel: FileChannel) : FileSink.PartFile {
        private val out: OutputStream = Channels.newOutputStream(channel)

        override fun write(bytes: ByteArray) {
            try {
                out.write(bytes)
            } catch (_: IOException) {
                throw SinkException("the file could not be written")
            }
        }

        override fun install(name: String) {
            try {
                channel.force(true)
                channel.close()
            } catch (_: IOException) {
                throw SinkException("the file could not be written")
            }
            DirectorySink.install(path, folder, name)
        }

        override fun delete() {
            try {
                channel.close()
            } catch (_: IOException) {
                // Closing is best effort; the file is removed next.
            }
            try {
                Files.deleteIfExists(path)
            } catch (_: IOException) {
                // Nothing more to do: the caller is already ending the transfer.
            }
        }

        override fun toString() = "PartFile { .. }"
    }

    override fun toString() = "DirectorySink { .. }"

    companion object {
        private const val MAX_TRIES = 10_000

        /**
         * A value chosen once per run; it only has to differ between runs
         * (dest.rs, `run_mark`), so a half file left by a killed run never has
         * the name of a new one. It protects nothing.
         */
        private val RUN_MARK: Int = java.security.SecureRandom().nextInt()

        private fun dir(folder: FileSink.Folder): Path =
            (folder as? Dir)?.path ?: throw SinkException("not a folder of this sink")

        /** The directory itself, symlinks resolved once, so later checks compare against the real place. */
        private fun realDir(path: Path): Path {
            val real = try {
                path.toRealPath()
            } catch (_: IOException) {
                throw SinkException("the folder is not a usable directory")
            }
            if (!Files.isDirectory(real)) throw SinkException("the folder is not a usable directory")
            return real
        }

        private fun sanitizedOrThrow(name: String): String = when (val n = sanitizeFileName(name)) {
            is SanitizedName.Ok -> n.name
            is SanitizedName.Refused -> throw SinkException(n.error.message)
        }

        /** "a.txt" -> "a.txt", "a (1).txt"...; ".rc" -> ".rc", ".rc (1)". */
        internal fun candidate(name: String, n: Int): String {
            if (n == 0) return name
            val dot = name.lastIndexOf('.')
            return if (dot > 0) "${name.substring(0, dot)} ($n)${name.substring(dot)}" else "$name ($n)"
        }

        /** True if anything at all is at [path], a dangling link included. */
        private fun taken(path: Path): Boolean = try {
            Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
            true
        } catch (_: NoSuchFileException) {
            false
        } catch (_: IOException) {
            throw SinkException("the folder could not be read")
        }

        /** The first free path for [name] directly inside [base]: `name`, then `name (1)`... */
        fun chooseDestination(base: Path, name: String): Path {
            val clean = sanitizedOrThrow(name)
            val real = realDir(base)
            for (n in 0 until MAX_TRIES) {
                val path = real.resolve(candidate(clean, n))
                if (!taken(path)) return path
            }
            throw SinkException("no free name was found")
        }

        /** Moves a verified temp file in [base] into place under a name that did not exist. */
        fun install(temp: Path, base: Path, name: String): Path {
            val real = realDir(base)
            val attrs = try {
                Files.readAttributes(temp, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
            } catch (_: IOException) {
                throw SinkException("the temporary file is not a plain file inside the folder")
            }
            val parent = try {
                temp.parent?.toRealPath()
            } catch (_: IOException) {
                null
            }
            if (!attrs.isRegularFile || parent != real) {
                throw SinkException("the temporary file is not a plain file inside the folder")
            }
            repeat(100) {
                val dest = chooseDestination(real, name)
                try {
                    Files.createLink(dest, temp)
                } catch (_: FileAlreadyExistsException) {
                    return@repeat
                } catch (_: IOException) {
                    throw SinkException("the file could not be put in place")
                } catch (_: UnsupportedOperationException) {
                    throw SinkException("the file could not be put in place")
                }
                try {
                    Files.delete(temp)
                } catch (_: IOException) {
                    throw SinkException("the temporary file could not be removed")
                }
                return dest
            }
            throw SinkException("no free name was found")
        }
    }
}
