package org.openplay.app.receive

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import org.openplay.core.net.ReceiverAdvertiser
import org.openplay.core.net.ReceiverTxt

/**
 * [ReceiverAdvertiser] over `NsdManager`: `_openplay._tcp` with the TXT keys of
 * [ReceiverTxt], which `fixtures/discovery/txt_record.json` pins to the Rust
 * receiver's. Holds a Wi-Fi multicast lock while registered, since many phones
 * drop multicast (and so mDNS queries) without one.
 *
 * Registration failing is degraded, not fatal, as in Rust: the server still
 * takes a sender given the address by hand. [log] gets only NsdManager's error
 * number.
 */
class NsdReceiverAdvertiser(context: Context, private val log: (String) -> Unit) : ReceiverAdvertiser {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
    private var lock: WifiManager.MulticastLock? = null
    private var listener: NsdManager.RegistrationListener? = null

    /** The name NsdManager registered, which differs from the one asked for after a clash. */
    @Volatile
    var registeredName: String? = null
        private set

    @Synchronized
    override fun register(instanceName: String, port: Int, txt: Map<String, String>) {
        check(listener == null) { "already registered" }
        val info = NsdServiceInfo().apply {
            serviceName = instanceName
            serviceType = ReceiverTxt.SERVICE_TYPE
            setPort(port)
            for ((key, value) in txt) setAttribute(key, value)
        }
        lock = wifi?.createMulticastLock("openplay-mdns")?.apply {
            setReferenceCounted(false)
            acquire()
        }
        val l = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {
                registeredName = info.serviceName
                log("mDNS service registered on port $port")
            }

            override fun onRegistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                log("mDNS registration failed: error $errorCode")
            }

            override fun onServiceUnregistered(info: NsdServiceInfo) {
                registeredName = null
            }

            override fun onUnregistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                log("mDNS unregistration failed: error $errorCode")
            }
        }
        listener = l
        nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, l)
    }

    @Synchronized
    override fun unregister() {
        listener?.let {
            try {
                nsd.unregisterService(it)
            } catch (e: IllegalArgumentException) {
                // Registration had failed: nothing to take down.
                log("mDNS unregister: ${e.javaClass.simpleName}")
            }
        }
        listener = null
        lock?.takeIf { it.isHeld }?.release()
        lock = null
    }
}
