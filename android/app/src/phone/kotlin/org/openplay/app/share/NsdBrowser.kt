package org.openplay.app.share

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import org.openplay.core.sender.ReceiverTarget

/**
 * Browses `_openplay._tcp` with `NsdManager`, holding a Wi-Fi multicast lock
 * while it does, and lists only entries that pass the Linux sender's rules
 * ([ReceiverTarget.Discovered.fromAdvert]: a port, an address and a valid `fp`,
 * the name cleaned). At most [MAX_RECEIVERS] are kept, as the Linux list.
 * Resolves one service at a time (`resolveService` takes one). Main thread.
 */
class NsdBrowser(context: Context, private val onChange: (List<ReceiverTarget.Discovered>) -> Unit) {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private val found = LinkedHashMap<String, ReceiverTarget.Discovered>()
    private val queue = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private var lock: WifiManager.MulticastLock? = null
    private var listener: NsdManager.DiscoveryListener? = null

    /** Starts browsing and takes the multicast lock. Does nothing while already browsing. */
    fun start() {
        if (listener != null) return
        lock = wifi?.createMulticastLock("openplay-share-browse")?.apply {
            setReferenceCounted(false)
            acquire()
        }
        val l = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) = main.post { enqueue(info) }.let {}

            override fun onServiceLost(info: NsdServiceInfo) = main.post {
                if (found.remove(info.serviceName) != null) onChange(found.values.toList())
            }.let {}

            override fun onDiscoveryStarted(serviceType: String) {}

            override fun onDiscoveryStopped(serviceType: String) {}

            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) = ShareService.log("browse failed to start: $errorCode")

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
        }
        listener = l
        nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, l)
    }

    /** Stops browsing, drops the services waiting to be resolved and releases the multicast lock. */
    fun stop() {
        listener?.let {
            try {
                nsd.stopServiceDiscovery(it)
            } catch (_: IllegalArgumentException) {
            }
        }
        listener = null
        queue.clear()
        lock?.release()
        lock = null
    }

    private fun enqueue(info: NsdServiceInfo) {
        if (found.size >= MAX_RECEIVERS && info.serviceName !in found) return
        queue.addLast(info)
        next()
    }

    @Suppress("DEPRECATION") // resolveService and host: the one API from 26 to 36.
    private fun next() {
        if (resolving || listener == null) return
        val info = queue.removeFirstOrNull() ?: return
        resolving = true
        nsd.resolveService(info, object : NsdManager.ResolveListener {
            override fun onServiceResolved(resolved: NsdServiceInfo) = main.post {
                resolving = false
                val attrs = resolved.attributes
                fun text(key: String) = attrs[key]?.let { String(it, Charsets.UTF_8) }
                val host = resolved.host?.hostAddress
                val target = ReceiverTarget.Discovered.fromAdvert(resolved.serviceName, text("dn"), text("fp"), listOfNotNull(host), resolved.port)
                if (target != null && listener != null) {
                    found[resolved.serviceName] = target
                    onChange(found.values.toList())
                }
                next()
            }.let {}

            override fun onResolveFailed(failed: NsdServiceInfo, errorCode: Int) = main.post {
                resolving = false
                next()
            }.let {}
        })
    }

    companion object {
        const val SERVICE_TYPE = "_openplay._tcp"
        const val MAX_RECEIVERS = 64
    }
}
