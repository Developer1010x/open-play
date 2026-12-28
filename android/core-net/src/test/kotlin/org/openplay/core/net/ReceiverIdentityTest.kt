package org.openplay.core.net

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotEquals
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import javax.naming.ldap.LdapName

/**
 * [Fingerprint] against the vectors in fixtures/crypto, and [ReceiverIdentity]: the generated certificate, saving
 * and loading with owner-only files, and a key that is not the certificate's being refused.
 */
class ReceiverIdentityTest {
    private fun fixture(name: String) =
        Json.parseToJsonElement(File(System.getProperty("openplay.fixtures"), name).readText()).jsonObject

    @Test
    fun `fingerprints match the ones Rust recorded`() {
        val cases = fixture("crypto/certificate_fingerprint.json").getValue("cases").jsonArray.map { it.jsonObject }
        var certificates = 0
        for (case in cases) {
            val der = case["cert_pem"]?.let {
                certificates++
                ReceiverIdentity.unpem("CERTIFICATE", it.jsonPrimitive.content)
            } ?: hex(case.getValue("der_hex").jsonPrimitive.content)
            val name = case.getValue("name").jsonPrimitive.content
            assertEquals(case.getValue("fingerprint").jsonPrimitive.content, Fingerprint.of(der), name)
            assertEquals(case.getValue("normalised").jsonPrimitive.content, Fingerprint.normalise(Fingerprint.of(der)), name)
        }
        assertEquals(1, certificates, "the fixture holds one real certificate")
        assertTrue(cases.size >= 4)
    }

    @Test
    fun `normalising keeps only hex digits in lower case`() {
        // The same table as fixtures/crypto/remembered.json's fingerprint_normalisation.
        val table = fixture("crypto/remembered.json").getValue("fingerprint_normalisation").jsonArray.map { it.jsonObject }
        for (row in table) {
            assertEquals(row.getValue("normalised").jsonPrimitive.content, Fingerprint.normalise(row.getValue("given").jsonPrimitive.content))
        }
    }

    @Test
    fun `a generated certificate is a self-signed P-256 v3 certificate like the Rust one`() {
        val id = ReceiverIdentity.generate()
        val cert = id.certificate
        assertEquals(3, cert.version)
        assertEquals("SHA256withECDSA", cert.sigAlgName)
        cert.verify(cert.publicKey) // self-signed, the signature checks out
        val key = cert.publicKey as ECPublicKey
        val p256 = java.security.AlgorithmParameters.getInstance("EC").apply { init(ECGenParameterSpec("secp256r1")) }
            .getParameterSpec(java.security.spec.ECParameterSpec::class.java)
        assertEquals(p256.curve, key.params.curve)
        assertEquals("CN=OpenPlay Device", LdapName(cert.subjectX500Principal.name).toString())
        assertEquals(cert.subjectX500Principal, cert.issuerX500Principal)
        assertEquals(listOf(listOf<Any>(2, "openplay.local")), cert.subjectAlternativeNames.map { it.toList() })
        assertEquals(java.time.Instant.parse("2024-01-01T00:00:00Z"), cert.notBefore.toInstant())
        assertEquals(java.time.Instant.parse("2034-01-01T00:00:00Z"), cert.notAfter.toInstant())
        assertTrue(cert.serialNumber.signum() > 0 && cert.serialNumber.bitLength() <= 159)
        assertTrue(Regex("([0-9A-F]{2}:){31}[0-9A-F]{2}").matches(id.fingerprint), id.fingerprint)
        assertEquals(Fingerprint.of(cert.encoded), id.fingerprint)
        assertNotEquals(id.fingerprint, ReceiverIdentity.generate().fingerprint)
    }

    @Test
    fun `the identity is saved owner-only and loaded again`(@TempDir tmp: Path) {
        val dir = tmp.resolve("data/openplay")
        val first = ReceiverIdentity.loadOrGenerate(dir)
        assertEquals("rwx------", PosixFilePermissions.toString(Files.getPosixFilePermissions(dir)))
        assertEquals("rw-------", PosixFilePermissions.toString(Files.getPosixFilePermissions(dir.resolve(ReceiverIdentity.KEY_FILENAME))))
        assertTrue(Files.readString(dir.resolve(ReceiverIdentity.KEY_FILENAME)).startsWith("-----BEGIN PRIVATE KEY-----\n"))
        assertTrue(Files.readString(dir.resolve(ReceiverIdentity.CERT_FILENAME)).startsWith("-----BEGIN CERTIFICATE-----\n"))
        assertTrue(Files.list(dir).use { s -> s.noneMatch { it.fileName.toString().endsWith(".tmp") } })

        val again = ReceiverIdentity.loadOrGenerate(dir)
        assertEquals(first.fingerprint, again.fingerprint)
        assertArrayEquals(first.certificateDer, again.certificateDer)
    }

    @Test
    fun `a key readable by others is tightened and reported`(@TempDir dir: Path) {
        val first = ReceiverIdentity.loadOrGenerate(dir)
        val key = dir.resolve(ReceiverIdentity.KEY_FILENAME)
        Files.setPosixFilePermissions(key, PosixFilePermissions.fromString("rw-r--r--"))
        val logged = mutableListOf<String>()
        val again = ReceiverIdentity.loadOrGenerate(dir) { logged += it }
        assertEquals(first.fingerprint, again.fingerprint)
        assertEquals("rw-------", PosixFilePermissions.toString(Files.getPosixFilePermissions(key)))
        assertTrue(logged.single().contains("may already have been copied"))
    }

    @Test
    fun `half an identity is replaced by a new one, loudly`(@TempDir dir: Path) {
        val first = ReceiverIdentity.loadOrGenerate(dir)
        Files.delete(dir.resolve(ReceiverIdentity.KEY_FILENAME))
        val logged = mutableListOf<String>()
        val second = ReceiverIdentity.loadOrGenerate(dir) { logged += it }
        assertNotEquals(first.fingerprint, second.fingerprint)
        assertTrue(logged.single().contains("NEW identity"))
    }

    @Test
    fun `a key that is not the certificate's is refused`(@TempDir dir: Path) {
        ReceiverIdentity.loadOrGenerate(dir.resolve("a"))
        ReceiverIdentity.loadOrGenerate(dir.resolve("b"))
        Files.copy(
            dir.resolve("b/${ReceiverIdentity.KEY_FILENAME}"),
            dir.resolve("a/${ReceiverIdentity.KEY_FILENAME}"),
            java.nio.file.StandardCopyOption.REPLACE_EXISTING,
        )
        assertThrows(IOException::class.java) { ReceiverIdentity.loadOrGenerate(dir.resolve("a")) }
    }

    private fun hex(s: String) = ByteArray(s.length / 2) { s.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
}
