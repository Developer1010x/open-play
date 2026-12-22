package org.openplay.core.net

import org.openplay.core.protocol.PROTOCOL_VERSION

/**
 * The mDNS record a receiver advertises, as the Rust receiver builds it
 * (`txt_record` in `crates/apps/openplay-receiver/src/net/mod.rs`, keys and
 * order of `TxtRecord::to_properties` in `crates/net/openplay-discovery/src/record.rs`).
 * Pinned by `fixtures/discovery/txt_record.json` (ReceiverTxtFixturesTest): a
 * Linux sender lists a phone only if this agrees with what it parses, and it
 * refuses one without a valid `fp`, never falling back to unpinned TLS.
 */
object ReceiverTxt {
    /** `SERVICE_TYPE` of openplay-discovery, `_openplay._tcp.local.`, without `.local.` as NsdManager wants it. */
    const val SERVICE_TYPE = "_openplay._tcp"

    /** `DEFAULT_PORT` of openplay-discovery and openplay-common. */
    const val DEFAULT_PORT = 7290

    /**
     * The TXT keys and values, in Rust's order. [fingerprint] must be
     * [ReceiverIdentity.fingerprint] and [port] [SignalingServer.port] (the
     * order in [ReceiverAdvertiser]).
     */
    fun properties(displayName: String, fingerprint: String, port: Int, framerate: Int): List<Pair<String, String>> {
        require(port in 1..65535) { "port must be 1..65535" }
        return listOf(
            "v" to PROTOCOL_VERSION.toString(),
            "dn" to displayName,
            "cap" to "",
            "vc" to "h264",
            "ac" to "",
            // What the Rust receiver tells senders: the most it takes, not the panel size.
            "res" to "1920x1080",
            "fps" to framerate.toString(),
            "fp" to fingerprint,
            "port" to port.toString(),
        )
    }
}
