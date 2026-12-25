package org.openplay.core.sender

import java.net.Socket
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedTrustManager

/**
 * The sender's TLS trust, as `client_config_pinned` and `client_config_unpinned`
 * in `crates/core/openplay-crypto/src/tls.rs`. The receiver's certificate is
 * self-signed, so no chain or host name is checked; only the leaf's SHA-256
 * fingerprint matters.
 */
internal object SenderTls {
    /** Accepts exactly the certificate whose fingerprint is [expected], and nothing else. */
    fun pinned(expected: String): Pair<SSLContext, SeenCertificate> {
        val want = Fingerprint.normalise(expected)
        require(want.length == 64) { "expected a 64-hex-digit SHA-256 fingerprint, got ${want.length} digits" }
        val seen = SeenCertificate()
        return context(Trust(seen) { fp -> if (Fingerprint.normalise(fp) != want) throw CertificateException("the receiver's certificate does not match its fingerprint") }) to seen
    }

    /**
     * Accepts any certificate and records which came. Only for a receiver added
     * by address: the code, bound to [SeenCertificate.fingerprint], is the check.
     */
    fun unpinned(): Pair<SSLContext, SeenCertificate> {
        val seen = SeenCertificate()
        return context(Trust(seen) {}) to seen
    }

    private fun context(trust: X509ExtendedTrustManager): SSLContext =
        SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), SecureRandom()) }

    private class Trust(private val seen: SeenCertificate, private val check: (String) -> Unit) : X509ExtendedTrustManager() {
        private fun server(chain: Array<out X509Certificate>?) {
            val leaf = chain?.firstOrNull() ?: throw CertificateException("the receiver showed no certificate")
            val fp = Fingerprint.of(leaf.encoded)
            check(fp)
            seen.fingerprint = fp
        }

        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) = server(chain)

        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?) = server(chain)

        override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?) = server(chain)

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) =
            throw CertificateException("a sender is never a TLS server")

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?) =
            throw CertificateException("a sender is never a TLS server")

        override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?) =
            throw CertificateException("a sender is never a TLS server")

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }
}

/** The fingerprint of the certificate a connection was given, once its handshake has run. */
internal class SeenCertificate {
    @Volatile
    var fingerprint: String? = null
}
