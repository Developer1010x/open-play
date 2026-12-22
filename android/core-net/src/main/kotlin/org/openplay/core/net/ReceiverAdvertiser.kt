package org.openplay.core.net

/**
 * Advertises the receiver as `_openplay._tcp` over mDNS. **Not implemented
 * here:** on Android it needs `NsdManager`, which is an Android API, so the
 * implementation belongs to the `app` module (docs/android-receiver-design.md,
 * section 4). This interface only fixes the order the app must keep:
 *
 * 1. [ReceiverIdentity.loadOrGenerate], which gives the fingerprint;
 * 2. [SignalingServer.bind], which gives the real port;
 * 3. [register], with `fp` set to [ReceiverIdentity.fingerprint] and `port`
 *    set to [SignalingServer.port], so the advertised fingerprint is always the
 *    certificate being served.
 *
 * A Linux sender refuses a discovered receiver without a valid `fp` and never
 * falls back to unpinned TLS; that refusal is correct and must not be worked
 * around on either side.
 */
interface ReceiverAdvertiser {
    /**
     * Registers the service. [txt] holds the keys of `TxtRecord::to_properties`
     * (`crates/net/openplay-discovery/src/record.rs`): `v`, `dn`, `cap`, `vc`,
     * `ac`, `res`, `fps`, `fp`, `port`.
     */
    fun register(instanceName: String, port: Int, txt: Map<String, String>)

    fun unregister()
}
