package org.openplay.core.net

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.math.BigInteger
import java.nio.channels.FileChannel
import java.nio.file.FileAlreadyExistsException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.FileAttribute
import java.nio.file.attribute.PosixFilePermission
import java.nio.file.attribute.PosixFilePermissions
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.PKCS8EncodedKeySpec
import java.util.Base64
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext

/** SHA-256 certificate fingerprints, as `certificate_fingerprint` in `crates/core/openplay-crypto/src/lib.rs` makes them. */
object Fingerprint {
    /**
     * SHA-256 of [der], upper-case hex pairs joined by `:` (`A3:B2:...`, 95
     * characters). This is the `fp` TXT value and the text the code is bound to.
     * Checked against `fixtures/crypto/certificate_fingerprint.json`.
     */
    fun of(der: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(der).joinToString(":") { "%02X".format(it.toInt() and 0xFF) }

    /** Lower-case hex with every non-hex character dropped, as `normalise` in `pairing.rs` and `tls.rs`. */
    fun normalise(fingerprint: String): String =
        fingerprint.filter { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }.lowercase()
}

/**
 * The receiver's TLS identity: a self-signed ECDSA P-256 certificate and its key,
 * the Kotlin side of `CertificateManager` (`crates/core/openplay-crypto/src/certs.rs`).
 *
 * The certificate carries what rcgen puts in the Rust one: X.509 v3, CN
 * "OpenPlay Device", a DNS name `openplay.local`, valid 2024-01-01 to 2034-01-01,
 * signed with ecdsa-with-SHA256. Nothing checks those fields (senders pin the
 * fingerprint), but a TLS client still has to parse the certificate.
 *
 * Files and modes are the Rust ones: `openplay.crt.pem` and `openplay.key.pem`
 * (PKCS#8 `PRIVATE KEY`) in a directory created 0700, the key written 0600 from
 * the start, through a temporary file and a rename. On a file system without
 * POSIX modes the files take the directory's access rules, as on Windows in Rust.
 */
class ReceiverIdentity private constructor(
    val certificate: X509Certificate,
    private val privateKey: PrivateKey,
) {
    /** The certificate as DER, exactly the bytes TLS presents. */
    val certificateDer: ByteArray get() = certificate.encoded

    /** [Fingerprint.of] the certificate: what goes in the `fp` TXT key, and what the gate binds the code to. */
    val fingerprint: String = Fingerprint.of(certificate.encoded)

    /** A TLS context that presents this certificate and asks the client for none (the code authenticates the sender). */
    fun sslContext(): SSLContext {
        val password = CharArray(0)
        val store = KeyStore.getInstance("PKCS12").apply {
            load(null, null)
            setKeyEntry("openplay", privateKey, password, arrayOf(certificate))
        }
        val keys = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm()).apply { init(store, password) }
        return SSLContext.getInstance("TLS").apply { init(keys.keyManagers, null, null) }
    }

    companion object {
        const val CERT_FILENAME = "openplay.crt.pem"
        const val KEY_FILENAME = "openplay.key.pem"

        /**
         * Loads the identity saved in [dir], or makes and saves a new one. Called
         * before the server binds and before the `fp` TXT key is registered, so the
         * advertised fingerprint is the one served.
         *
         * Only one of the two files present is a half identity: a new one is made,
         * the fingerprint changes and every sender must pair again ([log] says so).
         * A key readable by others is tightened to 0600 and [log] warns that it may
         * already be copied, as `enforce_key_permissions` in Rust.
         */
        fun loadOrGenerate(dir: Path, log: (String) -> Unit = {}): ReceiverIdentity {
            createPrivateDir(dir)
            val certPath = dir.resolve(CERT_FILENAME)
            val keyPath = dir.resolve(KEY_FILENAME)
            val haveCert = Files.exists(certPath)
            val haveKey = Files.exists(keyPath)
            if (haveCert && haveKey) return load(certPath, keyPath, log)
            if (haveCert != haveKey) {
                log("Only one of the certificate and key files exists. Generating a NEW identity: the fingerprint changes and every sender must pair again.")
            }
            val identity = generate()
            // Key first: the certificate marks a complete identity, so a crash in
            // between leaves a half identity, never a mismatched pair.
            writeAtomic(keyPath, pem("PRIVATE KEY", identity.privateKey.encoded), private = true)
            writeAtomic(certPath, pem("CERTIFICATE", identity.certificateDer), private = false)
            return identity
        }

        /** A new key pair and self-signed certificate, not saved. */
        fun generate(random: SecureRandom = SecureRandom()): ReceiverIdentity {
            val keys = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1"), random) }
                .generateKeyPair()
            val der = SelfSignedCertificate.build(keys.public as ECPublicKey, keys.private, random)
            return ReceiverIdentity(parseCertificate(der), keys.private)
        }

        // Not Files.readString: Android has no such method at any API level
        // (android-36 api-versions.xml), while Files.readAllBytes is there from 26.
        private fun readPem(path: Path): String = String(Files.readAllBytes(path), Charsets.US_ASCII)

        private fun load(certPath: Path, keyPath: Path, log: (String) -> Unit): ReceiverIdentity {
            enforceKeyPermissions(keyPath, log)
            val cert = parseCertificate(unpem("CERTIFICATE", readPem(certPath)))
            val key = KeyFactory.getInstance("EC").generatePrivate(
                PKCS8EncodedKeySpec(unpem("PRIVATE KEY", readPem(keyPath))),
            )
            // A key that does not belong to the certificate would fail every TLS
            // handshake with an error far from its cause. Refuse it here.
            val probe = "openplay identity check".toByteArray()
            val signature = Signature.getInstance("SHA256withECDSA").run {
                initSign(key)
                update(probe)
                sign()
            }
            val matches = Signature.getInstance("SHA256withECDSA").run {
                initVerify(cert.publicKey)
                update(probe)
                verify(signature)
            }
            if (!matches) throw IOException("$keyPath does not hold the key of $certPath")
            return ReceiverIdentity(cert, key)
        }

        private fun parseCertificate(der: ByteArray): X509Certificate =
            CertificateFactory.getInstance("X.509").generateCertificate(der.inputStream()) as X509Certificate

        private val posix: Boolean get() = "posix" in FileSystems.getDefault().supportedFileAttributeViews()

        private fun createPrivateDir(dir: Path) {
            if (posix) {
                Files.createDirectories(dir, PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")))
            } else {
                Files.createDirectories(dir)
            }
        }

        private fun enforceKeyPermissions(keyPath: Path, log: (String) -> Unit) {
            if (!posix) return
            val mode = Files.getPosixFilePermissions(keyPath)
            val loose = mode - setOf(PosixFilePermission.OWNER_READ, PosixFilePermission.OWNER_WRITE, PosixFilePermission.OWNER_EXECUTE)
            if (loose.isEmpty()) return
            log(
                "Private key is accessible to other users. Tightening it to 0600, but it may already have been " +
                    "copied: anyone holding a copy can impersonate this receiver. Delete the key to generate a new identity.",
            )
            Files.setPosixFilePermissions(keyPath, PosixFilePermissions.fromString("rw-------"))
        }

        /**
         * Writes through `<path>.tmp`: a stale temporary file is removed first, the
         * new one is created (0600 from the start when [private]), synced, then
         * renamed over [path]. A crash leaves the old file or the whole new one.
         */
        private fun writeAtomic(path: Path, contents: String, private: Boolean) {
            val temp = path.resolveSibling("${path.fileName}.tmp")
            try {
                Files.delete(temp)
            } catch (_: NoSuchFileException) {
            }
            val attributes: Array<FileAttribute<*>> =
                if (private && posix) arrayOf(PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------"))) else emptyArray()
            try {
                Files.createFile(temp, *attributes)
            } catch (e: FileAlreadyExistsException) {
                throw IOException("$temp appeared while writing $path", e)
            }
            FileChannel.open(temp, StandardOpenOption.WRITE).use { channel ->
                val bytes = java.nio.ByteBuffer.wrap(contents.toByteArray(Charsets.US_ASCII))
                while (bytes.hasRemaining()) channel.write(bytes)
                channel.force(true)
            }
            Files.move(temp, path, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        }

        internal fun pem(label: String, der: ByteArray): String =
            "-----BEGIN $label-----\n" +
                Base64.getMimeEncoder(64, "\n".toByteArray()).encodeToString(der) +
                "\n-----END $label-----\n"

        /** The DER of the first `label` block in [text]. */
        internal fun unpem(label: String, text: String): ByteArray {
            val begin = "-----BEGIN $label-----"
            val end = "-----END $label-----"
            val start = text.indexOf(begin)
            val stop = text.indexOf(end, start + begin.length)
            if (start < 0 || stop < 0) throw IOException("no $label block in the PEM text")
            return Base64.getMimeDecoder().decode(text.substring(start + begin.length, stop).trim())
        }
    }
}

/**
 * Builds the DER of a self-signed X.509 v3 certificate (RFC 5280, section 4.1).
 * The JDK has no public API for it, and a whole library for ~40 lines of DER is
 * not worth its weight on a phone; the JDK parses and verifies the result in the
 * tests, and so does rustls in the interop test.
 */
internal object SelfSignedCertificate {
    private const val SEQUENCE = 0x30
    private const val SET = 0x31
    private const val INTEGER = 0x02
    private const val BIT_STRING = 0x03
    private const val OCTET_STRING = 0x04
    private const val OID = 0x06
    private const val UTF8_STRING = 0x0C
    private const val UTC_TIME = 0x17

    // OIDs, DER content bytes.
    private val ECDSA_WITH_SHA256 = byteArrayOf(0x2A, 0x86.toByte(), 0x48, 0xCE.toByte(), 0x3D, 0x04, 0x03, 0x02) // 1.2.840.10045.4.3.2
    private val COMMON_NAME = byteArrayOf(0x55, 0x04, 0x03) // 2.5.4.3
    private val SUBJECT_ALT_NAME = byteArrayOf(0x55, 0x1D, 0x11) // 2.5.29.17

    // As rcgen is given them in certs.rs.
    private const val NOT_BEFORE = "240101000000Z"
    private const val NOT_AFTER = "340101000000Z"
    private const val CN = "OpenPlay Device"
    private const val DNS_NAME = "openplay.local"

    fun build(publicKey: ECPublicKey, privateKey: PrivateKey, random: SecureRandom): ByteArray {
        val algorithm = tlv(SEQUENCE, tlv(OID, ECDSA_WITH_SHA256)) // no parameters for ECDSA (RFC 5758)
        val name = tlv(SEQUENCE, tlv(SET, tlv(SEQUENCE, tlv(OID, COMMON_NAME), tlv(UTF8_STRING, CN.toByteArray()))))
        // Positive, at most 20 octets (RFC 5280 4.1.2.2): 127 random bits plus one.
        val serial = BigInteger(127, random).add(BigInteger.ONE).toByteArray()
        val san = tlv(SEQUENCE, tlv(0x82, DNS_NAME.toByteArray())) // [2] IMPLICIT dNSName
        val extensions = tlv(0xA3, tlv(SEQUENCE, tlv(SEQUENCE, tlv(OID, SUBJECT_ALT_NAME), tlv(OCTET_STRING, san))))
        val tbs = tlv(
            SEQUENCE,
            tlv(0xA0, tlv(INTEGER, byteArrayOf(2))), // [0] EXPLICIT version v3
            tlv(INTEGER, serial),
            algorithm,
            name,
            tlv(SEQUENCE, tlv(UTC_TIME, NOT_BEFORE.toByteArray()), tlv(UTC_TIME, NOT_AFTER.toByteArray())),
            name,
            publicKey.encoded, // already a DER SubjectPublicKeyInfo
            extensions,
        )
        // The JDK's SHA256withECDSA output is the DER Ecdsa-Sig-Value X.509 wants.
        val signature = Signature.getInstance("SHA256withECDSA").run {
            initSign(privateKey, random)
            update(tbs)
            sign()
        }
        return tlv(SEQUENCE, tbs, algorithm, tlv(BIT_STRING, byteArrayOf(0) + signature))
    }

    /** One DER tag-length-value; the value is the parts concatenated. */
    private fun tlv(tag: Int, vararg parts: ByteArray): ByteArray {
        val body = ByteArrayOutputStream().apply { parts.forEach { write(it) } }.toByteArray()
        val out = ByteArrayOutputStream()
        out.write(tag)
        val n = body.size
        when {
            n < 0x80 -> out.write(n)
            n <= 0xFF -> out.write(byteArrayOf(0x81.toByte(), n.toByte()))
            n <= 0xFFFF -> out.write(byteArrayOf(0x82.toByte(), (n shr 8).toByte(), n.toByte()))
            else -> error("DER value too long for a certificate: $n bytes")
        }
        out.write(body)
        return out.toByteArray()
    }
}
