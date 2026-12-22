package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.files.SinkException
import org.openplay.core.links.files.TransferId
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path

/** The unit tests of quick_send/dest.rs, ported. */
class DirectorySinkTest {
    @TempDir
    lateinit var dir: Path

    @TempDir
    lateinit var outside: Path

    private fun names(p: Path) = Files.newDirectoryStream(p).use { s -> s.map { it.fileName.toString() }.sorted() }

    @Test
    fun never_overwrites() {
        val a = DirectorySink.chooseDestination(dir, "a.txt")
        assertEquals("a.txt", a.fileName.toString())
        Files.write(a, "old".toByteArray())
        val b = DirectorySink.chooseDestination(dir, "a.txt")
        assertEquals("a (1).txt", b.fileName.toString())
        Files.write(b, "old".toByteArray())
        assertEquals("a (2).txt", DirectorySink.chooseDestination(dir, "a.txt").fileName.toString())
        Files.write(dir.resolve(".rc"), "x".toByteArray())
        assertEquals(".rc (1)", DirectorySink.chooseDestination(dir, ".rc").fileName.toString())
    }

    @Test
    fun hostile_names_never_get_a_path_and_errors_hold_no_name() {
        for (bad in listOf("../x", "/etc/passwd", "C:\\x", "a\u0000b", "CON")) {
            val e = assertThrows<SinkException> { DirectorySink.chooseDestination(dir, bad) }
            assertFalse(e.message!!.contains("etc") || e.message!!.contains("CON"))
        }
        assertThrows<SinkException> { DirectorySink.chooseDestination(dir.resolve("missing"), "a") }
    }

    @Test
    fun install_keeps_old_content_and_removes_temp() {
        val sink = DirectorySink(dir)
        Files.write(dir.resolve("a.txt"), "old".toByteArray())
        val part = sink.createTemp(sink.base, TransferId(7), 0)
        part.write("new".toByteArray())
        part.install("a.txt")
        assertArrayEquals("old".toByteArray(), Files.readAllBytes(dir.resolve("a.txt")))
        assertArrayEquals("new".toByteArray(), Files.readAllBytes(dir.resolve("a (1).txt")))
        assertEquals(listOf("a (1).txt", "a.txt"), names(dir))
        // The same temp name is refused only while it exists.
        sink.createTemp(sink.base, TransferId(7), 0)
        assertThrows<SinkException> { sink.createTemp(sink.base, TransferId(7), 0) }
    }

    @Test
    fun a_temp_file_is_owner_only_and_hidden() {
        val sink = DirectorySink(dir)
        sink.createTemp(sink.base, TransferId(1), 0)
        val temp = Files.newDirectoryStream(dir).use { it.single() }
        assertTrue(temp.fileName.toString().startsWith(".openplay-") && temp.fileName.toString().endsWith("-1-0.part"))
        if (Files.getFileStore(dir).supportsFileAttributeView("posix")) {
            assertEquals("rw-------", java.nio.file.attribute.PosixFilePermissions.toString(Files.getPosixFilePermissions(temp)))
        }
    }

    @Test
    fun install_refuses_a_temp_outside_the_folder_or_a_link() {
        val stray = outside.resolve("x.part")
        Files.write(stray, "x".toByteArray())
        assertThrows<SinkException> { DirectorySink.install(stray, dir, "a") }
        assertTrue(Files.exists(stray))
        val link = dir.resolve(".openplay-1-0.part")
        Files.createSymbolicLink(link, stray)
        assertThrows<SinkException> { DirectorySink.install(link, dir, "a") }
    }

    @Test
    fun a_planted_symlink_is_a_taken_name_not_a_way_out() {
        val victim = outside.resolve("victim")
        Files.write(victim, "precious".toByteArray())
        Files.createSymbolicLink(dir.resolve("a.txt"), victim)
        Files.createSymbolicLink(dir.resolve("b.txt"), outside.resolve("nope"))
        Files.createSymbolicLink(dir.resolve("d"), outside)
        val sink = DirectorySink(dir)
        val part = sink.createTemp(sink.base, TransferId(1), 0)
        part.write("evil".toByteArray())
        part.install("a.txt")
        assertArrayEquals("evil".toByteArray(), Files.readAllBytes(dir.resolve("a (1).txt")))
        assertArrayEquals("precious".toByteArray(), Files.readAllBytes(victim))
        assertEquals("b (1).txt", DirectorySink.chooseDestination(dir, "b.txt").fileName.toString())
        assertEquals("d (1)", DirectorySink.chooseDestination(dir, "d").fileName.toString())
        assertFalse(Files.exists(outside.resolve("nope")))
    }

    @Test
    fun a_base_that_is_a_symlink_resolves_to_the_real_folder() {
        val link = outside.resolve("Downloads")
        Files.createSymbolicLink(link, dir)
        assertEquals(dir.toRealPath(), DirectorySink.chooseDestination(link, "a").parent)
    }

    @Test
    fun a_received_folder_is_always_a_new_folder() {
        Files.createDirectory(dir.resolve("Photos"))
        Files.write(dir.resolve("Photos/mine.jpg"), "mine".toByteArray())
        val sink = DirectorySink(dir)
        sink.createFolderRoot("Photos")
        sink.createFolderRoot("Photos")
        assertEquals(listOf("Photos", "Photos (1)", "Photos (2)"), names(dir))
        assertEquals(listOf("mine.jpg"), names(dir.resolve("Photos")))
        Files.createDirectory(dir.resolve("v1.2"))
        sink.createFolderRoot("v1.2")
        assertTrue(Files.isDirectory(dir.resolve("v1.2 (1)")))
        // A file with the folder's name does not stop it and is kept.
        Files.write(dir.resolve("Docs"), "a file".toByteArray())
        sink.createFolderRoot("Docs")
        assertTrue(Files.isDirectory(dir.resolve("Docs (1)")))
    }

    @Test
    fun hostile_folder_names_make_nothing() {
        val sink = DirectorySink(dir)
        val root = sink.createFolderRoot("ok")
        for (bad in listOf("..", ".", "", "a/b", "/etc", "C:", "con", "x\u0000y")) {
            assertThrows<SinkException> { sink.createFolderRoot(bad) }
            assertThrows<SinkException> { sink.ensureSubdir(root, bad) }
        }
        assertEquals(listOf("ok"), names(dir))
        assertTrue(names(dir.resolve("ok")).isEmpty())
    }

    @Test
    fun a_subfolder_is_made_once_and_a_file_or_link_in_its_place_is_refused() {
        val sink = DirectorySink(dir)
        val root = sink.createFolderRoot("Photos")
        val year = sink.ensureSubdir(root, "2026")
        sink.ensureSubdir(root, "2026")
        sink.ensureSubdir(year, "12")
        assertTrue(Files.isDirectory(dir.resolve("Photos/2026/12")))
        assertEquals(listOf("2026"), names(dir.resolve("Photos")))
        Files.write(dir.resolve("Photos/file"), "file".toByteArray())
        assertThrows<SinkException> { sink.ensureSubdir(root, "file") }
        Files.createSymbolicLink(dir.resolve("Photos/link"), outside)
        assertThrows<SinkException> { sink.ensureSubdir(root, "link") }
        assertTrue(names(outside).isEmpty())
        assertTrue(Files.isSymbolicLink(dir.resolve("Photos/link")) && Files.isRegularFile(dir.resolve("Photos/file"), LinkOption.NOFOLLOW_LINKS))
    }
}
