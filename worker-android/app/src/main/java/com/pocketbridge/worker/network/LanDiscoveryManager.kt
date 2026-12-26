package com.pocketbridge.worker.network

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log
import com.pocketbridge.worker.BuildConfig
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.Collections

/**
 * Manages local network (LAN) mDNS/DNS-SD discovery via Android NsdManager
 * and enumerates active non-loopback IPv4 interface addresses for guided pairing.
 */
class LanDiscoveryManager(private val context: Context) {

    companion object {
        private const val TAG = "LanDiscoveryManager"
        const val SERVICE_TYPE = "_pocketbridge._tcp."
        const val DEFAULT_SERVICE_NAME = "PocketBridge-Worker"

        fun enumerateLanIpv4Addresses(): List<String> {
            val result = mutableListOf<String>()
            try {
                val interfaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
                for (intf in Collections.list(interfaces)) {
                    if (!intf.isUp || intf.isLoopback) continue
                    for (addr in Collections.list(intf.inetAddresses)) {
                        if (addr is Inet4Address && !addr.isLoopbackAddress) {
                            val host = addr.hostAddress
                            if (!host.isNullOrBlank()) {
                                result.add(host)
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                Log.w(TAG, "Failed to enumerate network interfaces: ${e.message}")
            }
            return result.distinct().sorted()
        }
    }

    private val nsdManager: NsdManager? =
        context.getSystemService(Context.NSD_SERVICE) as? NsdManager

    private var registrationListener: NsdManager.RegistrationListener? = null
    private var isRegistered = false

    private val _lanAddresses = MutableStateFlow<List<String>>(emptyList())
    val lanAddresses: StateFlow<List<String>> = _lanAddresses

    fun refreshAddresses(): List<String> {
        val addrs = enumerateLanIpv4Addresses()
        _lanAddresses.value = addrs
        return addrs
    }

    @Synchronized
    fun startAdvertising(port: Int, workerId: String) {
        refreshAddresses()
        stopAdvertising()

        val manager = nsdManager ?: run {
            Log.w(TAG, "NsdManager unavailable on device")
            return
        }

        val serviceInfo = NsdServiceInfo().apply {
            serviceName = "$DEFAULT_SERVICE_NAME-${workerId.take(6)}"
            serviceType = SERVICE_TYPE
            setPort(port)
            setAttribute("name", "${Build.MANUFACTURER} ${Build.MODEL}".trim())
            setAttribute("version", BuildConfig.VERSION_NAME)
            setAttribute("worker_id", workerId)
            setAttribute("auth", "1")
        }

        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {
                synchronized(this@LanDiscoveryManager) {
                    isRegistered = true
                }
                Log.i(TAG, "NSD service registered: ${info.serviceName} (${info.serviceType}) on port $port")
            }

            override fun onRegistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                synchronized(this@LanDiscoveryManager) {
                    isRegistered = false
                    if (registrationListener === this) {
                        registrationListener = null
                    }
                }
                Log.e(TAG, "NSD registration failed: errorCode=$errorCode")
            }

            override fun onServiceUnregistered(arg0: NsdServiceInfo) {
                synchronized(this@LanDiscoveryManager) {
                    isRegistered = false
                    if (registrationListener === this) {
                        registrationListener = null
                    }
                }
                Log.i(TAG, "NSD service unregistered: ${arg0.serviceName}")
            }

            override fun onUnregistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                Log.w(TAG, "NSD unregistration failed: errorCode=$errorCode")
            }
        }

        registrationListener = listener
        try {
            manager.registerService(serviceInfo, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (e: Exception) {
            Log.e(TAG, "Failed to register NSD service: ${e.message}")
            registrationListener = null
        }
    }

    @Synchronized
    fun isAdvertising(): Boolean = registrationListener != null

    @Synchronized
    fun stopAdvertising() {
        val listener = registrationListener ?: return
        registrationListener = null
        if (isRegistered) {
            try {
                nsdManager?.unregisterService(listener)
            } catch (e: Exception) {
                Log.w(TAG, "Error unregistering NSD service: ${e.message}")
            }
        }
        isRegistered = false
    }
}
