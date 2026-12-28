package org.openplay.app.receive.links

import java.nio.file.Files
import java.nio.file.Path
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir

/**
 * [ReceivedFiles]: which names are half files, the clean-up after a killed run, and exporting
 * verified files without writing over one or following a link.
 */
class ReceivedFilesTest {
    @TempDir
    lateinit var tmp: Path

    @Test
    fun `only OpenPlay's half-file names are half files`() {
        assertTrue(ReceivedFiles.isTempName(".openplay-0a1b2c3d-1-0.part"))
        for (name in listOf(
            "openplay-0a1b2c3d-1-0.part", ".openplay-0A1B2C3D-1-0.part", ".openplay-0a1b2c3-1-0.part",
            ".openplay-0a1b2c3d-1.part", ".openplay-0a1b2c3d-1-0-2.part", ".openplay-0a1b2c3d-x-0.part",
            ".openplay-0a1b2c3d-1-0.part.txt", "report.part",
        )) {
            assertFalse(ReceivedFiles.isTempName(name), name)
        }
    }

    @Test
    fun `clean-up removes half files of an earlier run and exports what was verified`() {
        val root = tmp.resolve("staging")
        val t = Files.createDirectories(root.resolve("t1/Photos"))
        Files.write(root.resolve("t1/.openplay-0a1b2c3d-1-0.part"), byteArrayOf(1))
        Files.write(t.resolve(".openplay-0a1b2c3d-1-1.part"), byteArrayOf(2))
        Files.write(t.resolve("kept.jpg"), byteArrayOf(3))
        Files.write(root.resolve("t1/notes.txt"), byteArrayOf(4))
        val out = Files.createDirectories(tmp.resolve("out"))
        val files = ReceivedFiles(root, AndroidLinks.AppFolderExporter(out, "out"), { it.run() })
        var told: Pair<Int, String>? = null
        files.cleanUp { n, where -> told = n to where }
        assertEquals(2 to "out", told, "the person is told the earlier files were saved")
        assertEquals(listOf(3.toByte()), Files.readAllBytes(out.resolve("Photos/kept.jpg")).toList())
        assertEquals(listOf(4.toByte()), Files.readAllBytes(out.resolve("notes.txt")).toList())
        assertEquals(0, Files.list(root).count(), "the old transfer's folder is gone")
        assertFalse(Files.list(out).anyMatch { it.fileName.toString().endsWith(".part") })
    }

    @Test
    fun `export never writes over a file and a sent folder is always new`() {
        val out = Files.createDirectories(tmp.resolve("out"))
        Files.write(out.resolve("a.txt"), byteArrayOf(9))
        Files.createDirectories(out.resolve("Photos"))
        val files = ReceivedFiles(tmp.resolve("staging"), AndroidLinks.AppFolderExporter(out, "out"), { it.run() })
        val dir = files.newTransferDir()
        Files.write(dir.resolve("a.txt"), byteArrayOf(1))
        Files.createDirectories(dir.resolve("Photos"))
        Files.write(dir.resolve("Photos/b.jpg"), byteArrayOf(2))
        var result: ReceivedFiles.Exported? = null
        files.finish(dir) { result = it }
        assertEquals(ReceivedFiles.Exported(2, "out", failed = false), result)
        assertEquals(listOf(9.toByte()), Files.readAllBytes(out.resolve("a.txt")).toList(), "the old file is untouched")
        assertEquals(listOf(1.toByte()), Files.readAllBytes(out.resolve("a (1).txt")).toList())
        assertEquals(listOf(2.toByte()), Files.readAllBytes(out.resolve("Photos (1)/b.jpg")).toList())
        assertFalse(Files.exists(dir))
    }

    @Test
    fun `a link in a transfer folder is neither exported nor followed`() {
        val outside = Files.write(tmp.resolve("secret.txt"), byteArrayOf(7))
        val out = Files.createDirectories(tmp.resolve("out"))
        val files = ReceivedFiles(tmp.resolve("staging"), AndroidLinks.AppFolderExporter(out, "out"), { it.run() })
        val dir = files.newTransferDir()
        Files.createSymbolicLink(dir.resolve("link.txt"), outside)
        assertTrue(ReceivedFiles.verifiedFiles(dir).isEmpty())
        files.finish(dir) {}
        assertTrue(Files.exists(outside), "deleting the folder removed the link, not its target")
        assertEquals(0, Files.list(out).count())
    }
}
