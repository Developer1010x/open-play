package org.openplay.core.crypto

import java.io.File

/**
 * The native methods of `crates/core/openplay-crypto-jni` (`src/jni_api.rs`, one
 * `Java_org_openplay_core_crypto_Pairing_*` function each). The class name, the
 * package and every signature must match those symbols exactly, or the JVM
 * cannot bind them. The rules each handle keeps are in that crate's README
 * ("Rules the handles keep"); [JniPairingEngine] is the receiver's use of them.
 *
 * Every byte array is ASCII text, as `pairing.rs` uses it. A failure throws
 * `RuntimeException("Rust error: openplay pairing error <n> <NAME>")` and a
 * panic `RuntimeException("Rust panic: ...")`; neither message holds a code or
 * a secret.
 *
 * Nothing is loaded by itself: call [load] once with the library's path before
 * any other method. On Android that is the file in
 * `applicationInfo.nativeLibraryDir`; in the JVM tests it is the cargo build.
 */
object Pairing {
    const val SENDER = 0
    const val RECEIVER = 1

    @Volatile
    private var loadedFrom: String? = null

    /**
     * Loads `libopenplay_crypto_jni` from [library], an absolute path. A second
     * call with the same path does nothing; another path is refused, since the
     * JVM binds the native methods to the first library only.
     */
    @Synchronized
    fun load(library: File) {
        require(library.isAbsolute) { "the JNI library path must be absolute" }
        val path = library.canonicalPath
        loadedFrom?.let {
            check(it == path) { "the JNI library is already loaded from another path" }
            return
        }
        System.load(path)
        loadedFrom = path
    }

    val isLoaded: Boolean get() = loadedFrom != null

    @JvmStatic external fun randomHex(): ByteArray

    @JvmStatic external fun senderIdFor(installId: ByteArray, receiverFingerprint: ByteArray): ByteArray

    // ── Code exchange ──

    @JvmStatic external fun startReceiver(ownFingerprint: ByteArray): Long

    @JvmStatic external fun startSender(typedCode: ByteArray, receiverFingerprint: ByteArray): Long

    @JvmStatic external fun code(handle: Long): ByteArray

    @JvmStatic external fun message(handle: Long): ByteArray

    @JvmStatic external fun finish(handle: Long, peerMessage: ByteArray)

    @JvmStatic external fun makeProof(handle: Long): ByteArray

    @JvmStatic external fun checkProof(handle: Long, proof: ByteArray): Boolean

    @JvmStatic external fun rememberedSecret(handle: Long): ByteArray

    // ── Remembered device ──

    @JvmStatic external fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray): Long

    @JvmStatic external fun authNonce(handle: Long): ByteArray

    @JvmStatic external fun authSetPeerNonce(handle: Long, peerNonce: ByteArray)

    @JvmStatic external fun authProof(handle: Long): ByteArray

    @JvmStatic external fun authCheck(handle: Long, proof: ByteArray): Boolean

    // ── Both kinds ──

    @JvmStatic external fun free(handle: Long)
}
