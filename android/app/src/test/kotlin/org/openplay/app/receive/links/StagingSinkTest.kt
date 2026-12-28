package org.openplay.app.receive.links

import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.links.files.SinkException
import org.openplay.core.links.files.TransferId

/**
 * [StagingSink]: a file stays a private half file until installed and never replaces another,
 * delete leaves nothing, and refused names and links are turned away.
 */
class StagingSinkTest {
    @TempDir
    lateinit var tmp: Path

    private fun names(dir: Path) = Files.newDirectoryStream(dir).use { s -> s.map { it.fileName.toString() }.sorted() }

    @Test
    fun `a file is a private half file until it is installed, and never replaces another`() {
        Files.write(tmp.resolve("a.txt"), byteArrayOf(9))
        val sink = StagingSink(tmp)
        val part = sink.createTemp(sink.base, TransferId(3), 0)
        val temp = names(tmp).single { it != "a.txt" }
        assertTrue(ReceivedFiles.isTempName(temp), temp)
        assertEquals("rw-------", PosixFilePermissions.toString(Files.getPosixFilePermissions(tmp.resolve(temp))))
        part.write(byteArrayOf(1, 2))
        part.install("a.txt")
        assertEquals(listOf("a (1).txt", "a.txt"), names(tmp))
        assertEquals(listOf<Byte>(9), Files.readAllBytes(tmp.resolve("a.txt")).toList())
        assertEquals(listOf<Byte>(1, 2), Files.readAllBytes(tmp.resolve("a (1).txt")).toList())
    }

    @Test
    fun `delete leaves nothing, and a sent folder is always a new one`() {
        val sink = StagingSink(tmp)
        sink.createTemp(sink.base, TransferId(1), 0).delete()
        assertTrue(names(tmp).isEmpty())
        Files.createDirectory(tmp.resolve("Photos"))
        val root = sink.createFolderRoot("Photos")
        val inner = sink.ensureSubdir(root, "2026")
        sink.createTemp(inner, TransferId(1), 1).apply { write(byteArrayOf(5)) }.install("x.jpg")
        assertTrue(Files.isRegularFile(tmp.resolve("Photos (1)/2026/x.jpg")))
        assertTrue(names(tmp.resolve("Photos")).isEmpty(), "the folder that was there is untouched")
    }

    @Test
    fun `a name the rules refuse, or a link where a folder should be, is refused`() {
        val sink = StagingSink(tmp)
        assertThrows(SinkException::class.java) { sink.createFolderRoot("..") }
        assertThrows(SinkException::class.java) { sink.createFolderRoot("a/b") }
        val outside = Files.createDirectory(tmp.resolve("outside"))
        val root = sink.createFolderRoot("Sent")
        Files.createSymbolicLink(tmp.resolve("Sent/linked"), outside)
        assertThrows(SinkException::class.java) { sink.ensureSubdir(root, "linked") }
        assertFalse(Files.list(outside).findAny().isPresent)
    }
}
