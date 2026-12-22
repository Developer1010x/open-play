package org.openplay.app.receive.links

import java.io.IOException
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.SimpleFileVisitor
import java.nio.file.attribute.BasicFileAttributes
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicLong

/**
 * Where Quick Send puts files, in two steps.
 *
 * 1. A transfer is received into a folder of its own under [root], in the app's
 *    private storage, by core-links' `DirectorySink`: a file arrives as a hidden
 *    `.openplay-…part` and gets its name only once its size and SHA-256 match
 *    (the sink and the `Receiver` hold those rules; this class adds none).
 * 2. When the transfer is over, for any reason, the files that were verified
 *    are handed to the [Exporter] (Downloads through MediaStore on API 29+, the
 *    app's own folder on 26–28; neither needs a storage permission), and the
 *    transfer's folder is deleted. Nothing is opened.
 *
 * [cleanUp] runs once before the first transfer: it removes half files left by
 * a run that was killed (Rust's `remove_stale_temps`, here with no age check:
 * [root] is private to this app and no transfer is running yet) and exports
 * files that were verified but not yet exported when that run died.
 *
 * No file name or path is logged; only counts.
 */
class ReceivedFiles(
    private val root: Path,
    private val exporter: Exporter,
    /** Copies can take a while for a large file: they run here, never on the links thread. */
    private val worker: Executor,
    private val log: (String) -> Unit = {},
) {
    /** Puts verified files where the person finds them. */
    interface Exporter {
        /** Where files go, in words for the screen ("Downloads/OpenPlay"). */
        val where: String

        /**
         * Exports every file of [transfer] (its loose files, and its folders with
         * what is in them, as [ReceivedFiles.verifiedFiles] lists them), never
         * over an existing file. Returns how many were exported.
         */
        @Throws(IOException::class)
        fun export(transfer: Path, files: List<VerifiedFile>): Int
    }

    /** A file that passed its checks, with its path inside the transfer's folder. */
    class VerifiedFile(val source: Path, val dirs: List<String>, val name: String) {
        override fun toString() = "VerifiedFile { .. }"
    }

    /** What one export did. */
    data class Exported(val files: Int, val where: String, val failed: Boolean)

    private val next = AtomicLong(System.currentTimeMillis())

    /** A new, empty folder for one transfer. */
    @Throws(IOException::class)
    fun newTransferDir(): Path {
        Files.createDirectories(root)
        while (true) {
            val dir = root.resolve("t" + next.incrementAndGet())
            try {
                return Files.createDirectory(dir)
            } catch (_: java.nio.file.FileAlreadyExistsException) {
                continue
            }
        }
    }

    /** Exports what [dir] holds, deletes it, then calls [done] (on the worker thread). */
    fun finish(dir: Path, done: (Exported) -> Unit) {
        worker.execute { done(exportAndDelete(dir)) }
    }

    /**
     * Before the first transfer: half files of an earlier run go, verified ones are
     * exported, and [exported] is told how many and where (only when there were some).
     */
    fun cleanUp(exported: (count: Int, where: String) -> Unit = { _, _ -> }) {
        worker.execute {
            if (!Files.isDirectory(root, LinkOption.NOFOLLOW_LINKS)) return@execute
            val removed = removeStaleTemps(root)
            var saved = 0
            val leftovers = try {
                // Not Stream.toList(): Android has it only from API 34.
                Files.newDirectoryStream(root).use { s -> s.filter { Files.isDirectory(it, LinkOption.NOFOLLOW_LINKS) } }
            } catch (_: IOException) {
                emptyList()
            }
            for (dir in leftovers) saved += exportAndDelete(dir).files
            if (removed > 0 || saved > 0) {
                log("quick send clean-up: removed $removed half file(s), exported $saved left by an earlier run")
            }
            if (saved > 0) exported(saved, exporter.where)
        }
    }

    private fun exportAndDelete(dir: Path): Exported {
        val files = verifiedFiles(dir)
        var failed = false
        val count = if (files.isEmpty()) {
            0
        } else {
            try {
                exporter.export(dir, files)
            } catch (e: IOException) {
                log("quick send export failed: ${e.javaClass.simpleName}")
                failed = true
                0
            } catch (e: SecurityException) {
                log("quick send export failed: ${e.javaClass.simpleName}")
                failed = true
                0
            }
        }
        deleteTree(dir)
        return Exported(count, exporter.where, failed)
    }

    companion object {
        /** Folders below the transfer's own (`Limits.max_depth`), and entries looked at, as Rust's sweep. */
        private const val MAX_DEPTH = 8
        private const val MAX_SWEEP_ENTRIES = 100_000

        /** `.openplay-<8 lowercase hex>-<digits>-<digits>.part`: a file in progress (`is_stale_temp_name`). */
        fun isTempName(name: String): Boolean {
            if (!name.startsWith(".openplay-") || !name.endsWith(".part")) return false
            val parts = name.removePrefix(".openplay-").removeSuffix(".part").split('-')
            if (parts.size != 3) return false
            val (mark, id, index) = parts
            fun digits(s: String) = s.isNotEmpty() && s.all { it in '0'..'9' }
            return mark.length == 8 && mark.all { it in '0'..'9' || it in 'a'..'f' } && digits(id) && digits(index)
        }

        /**
         * Removes every half file under [base] (links are never followed and never
         * removed). Returns how many went. Only for a folder no transfer is writing to.
         */
        fun removeStaleTemps(base: Path): Int {
            var removed = 0
            var seen = 0
            fun sweep(dir: Path, depth: Int) {
                val entries = try {
                    Files.newDirectoryStream(dir).use { it.toList() }
                } catch (_: IOException) {
                    return
                }
                for (path in entries) {
                    if (++seen > MAX_SWEEP_ENTRIES) return
                    val attrs = try {
                        Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
                    } catch (_: IOException) {
                        continue
                    }
                    if (attrs.isDirectory) {
                        if (depth > 0) sweep(path, depth - 1)
                    } else if (attrs.isRegularFile && isTempName(path.fileName.toString())) {
                        try {
                            Files.delete(path)
                            removed++
                        } catch (_: IOException) {
                        }
                    }
                }
            }
            sweep(base, MAX_DEPTH + 1)
            return removed
        }

        /**
         * The verified files of one transfer's folder: plain files that are not
         * half files, at most [MAX_DEPTH] folders down. Links are skipped.
         */
        fun verifiedFiles(transfer: Path): List<VerifiedFile> {
            val out = ArrayList<VerifiedFile>()
            if (!Files.isDirectory(transfer, LinkOption.NOFOLLOW_LINKS)) return out
            try {
                Files.walkFileTree(
                    transfer,
                    emptySet(),
                    MAX_DEPTH + 1,
                    object : SimpleFileVisitor<Path>() {
                        override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                            val name = file.fileName.toString()
                            if (attrs.isRegularFile && !attrs.isSymbolicLink && !isTempName(name)) {
                                val rel = transfer.relativize(file)
                                val dirs = (0 until rel.nameCount - 1).map { rel.getName(it).toString() }
                                out += VerifiedFile(file, dirs, name)
                            }
                            return FileVisitResult.CONTINUE
                        }

                        override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult = FileVisitResult.CONTINUE
                    },
                )
            } catch (_: IOException) {
            }
            return out.sortedBy { (it.dirs + it.name).joinToString("/") }
        }

        /** Deletes [dir] and everything in it; a link is removed, never followed. */
        fun deleteTree(dir: Path) {
            if (!Files.exists(dir, LinkOption.NOFOLLOW_LINKS)) return
            try {
                Files.walkFileTree(
                    dir,
                    object : SimpleFileVisitor<Path>() {
                        override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                            Files.deleteIfExists(file)
                            return FileVisitResult.CONTINUE
                        }

                        override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult {
                            try {
                                Files.deleteIfExists(file)
                            } catch (_: IOException) {
                            }
                            return FileVisitResult.CONTINUE
                        }

                        override fun postVisitDirectory(d: Path, exc: IOException?): FileVisitResult {
                            try {
                                Files.deleteIfExists(d)
                            } catch (_: IOException) {
                            }
                            return FileVisitResult.CONTINUE
                        }
                    },
                )
            } catch (_: IOException) {
            }
        }
    }
}
