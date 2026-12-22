package org.openplay.core.crypto

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.junit.jupiter.api.io.TempDir
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions

/** The file is Rust's `PairedStore` format (pairing.rs), so either receiver can read the other's. */
class PairedSendersFileTest {
    @TempDir
    lateinit var dir: Path

    private val path get() = dir.resolve("data").resolve(PairedSendersFile.FILE_NAME)

    @Test
    fun `a missing file is an empty store`() {
        assertNull(PairedSendersFile(path).secret("openplay-a"))
        assertEquals(0, PairedSendersFile(path).count())
    }

    @Test
    fun `written as serde_json writes a BTreeMap, keys without colons in lower case`() {
        val store = PairedSendersFile(path)
        store.remember("openplay-B", "22".toByteArray())
        store.remember("AA:BB", "11".toByteArray())
        assertEquals("""{"aabb":"11","openplay-b":"22"}""", Files.readString(path))
        assertArrayEquals("11".toByteArray(), store.secret("aa:bb"))
        assertArrayEquals("22".toByteArray(), store.secret("openplay-b"))
        assertEquals(2, store.count())
        assertTrue(Files.notExists(dir.resolve("data").resolve("paired-senders.tmp")), "no side file left")
    }

    @Test
    fun `reads a file the Rust receiver wrote`() {
        Files.createDirectories(path.parent)
        Files.writeString(path, """{"openplay-0123":"c10a955b","openplay-ffff":"ab"}""")
        assertArrayEquals("c10a955b".toByteArray(), PairedSendersFile(path).secret("openplay-0123"))
    }

    @Test
    fun `the file is 0600 and a directory it makes is 0700`() {
        PairedSendersFile(path).remember("openplay-a", "11".toByteArray())
        assertEquals("rw-------", PosixFilePermissions.toString(Files.getPosixFilePermissions(path)))
        assertEquals("rwx------", PosixFilePermissions.toString(Files.getPosixFilePermissions(path.parent)))
    }

    @Test
    fun `a damaged file is an error, kept aside, never read as empty and written over`() {
        Files.createDirectories(path.parent)
        Files.writeString(path, "{not json")
        val store = PairedSendersFile(path)
        val e = assertThrows<IOException> { store.secret("openplay-a") }
        assertTrue("not json" !in e.message.orEmpty(), "the content is not in the message")
        assertEquals("{not json", Files.readString(path.resolveSibling("${path.fileName}.corrupt")))

        // A second damage keeps the first copy.
        Files.writeString(path, """{"a":1}""")
        assertThrows<IOException> { store.remember("openplay-a", "11".toByteArray()) }
        assertEquals("{not json", Files.readString(path.resolveSibling("${path.fileName}.corrupt")))
        assertEquals("""{"a":1}""", Files.readString(path.resolveSibling("${path.fileName}.corrupt.1")))
    }

    @Test
    fun `a damaged file's error carries none of its content, not even as a cause`() {
        Files.createDirectories(path.parent)
        Files.writeString(path, """{"openplay-a":"c10a955b05cb6844d6","openplay-b": c10a955b""")
        val e = assertThrows<IOException> { PairedSendersFile(path).secret("openplay-a") }
        var t: Throwable? = e
        while (t != null) {
            assertTrue("c10a955b" !in t.message.orEmpty(), "a secret in: ${t.javaClass.simpleName}")
            t = t.cause
        }
        assertNull(e.cause, "the parser's exception may quote the file")
    }

    @Test
    fun `forget all removes every sender`() {
        val store = PairedSendersFile(path)
        store.remember("openplay-a", "11".toByteArray())
        store.forgetAll()
        assertNull(store.secret("openplay-a"))
        store.forgetAll() // nothing there: no error
    }
}
