package com.floatlyrics.android.discovery

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import androidx.annotation.RequiresApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.net.Inet4Address
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

data class DiscoveredServer(
    val serviceName: String,
    val displayName: String,
    val host: String,
    val port: Int,
)

class MdnsDiscoveryManager(context: Context) {

    companion object {
        private const val SERVICE_TYPE = "_floatlyrics._tcp."
    }

    private val appContext = context.applicationContext
    private val nsdManager = appContext.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private val callbackExecutor = Executors.newSingleThreadExecutor()

    private val _servers = MutableStateFlow<List<DiscoveredServer>>(emptyList())
    val servers: StateFlow<List<DiscoveredServer>> = _servers.asStateFlow()

    private val _isDiscovering = MutableStateFlow(false)
    val isDiscovering: StateFlow<Boolean> = _isDiscovering.asStateFlow()

    private val serverMap = ConcurrentHashMap<String, DiscoveredServer>()
    private val activeInfoCallbacks = ConcurrentHashMap<String, Any>()

    private val resolveQueue = ArrayDeque<NsdServiceInfo>()
    private var isResolvingLegacy = false
    private val lock = Any()

    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null

    fun start() {
        synchronized(lock) {
            if (discoveryListener != null) return
            serverMap.clear()
            _servers.value = emptyList()

            try {
                multicastLock = wifiManager?.createMulticastLock("FloatLyricsMdns")?.apply {
                    setReferenceCounted(false)
                    acquire()
                }
            } catch (_: Exception) {
            }

            val listener = object : NsdManager.DiscoveryListener {
                override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {
                    _isDiscovering.value = false
                    stop()
                }

                override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {
                    _isDiscovering.value = false
                }

                override fun onDiscoveryStarted(serviceType: String?) {
                    _isDiscovering.value = true
                }

                override fun onDiscoveryStopped(serviceType: String?) {
                    _isDiscovering.value = false
                }

                override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        registerModernCallback(serviceInfo)
                    } else {
                        enqueueLegacyResolve(serviceInfo)
                    }
                }

                override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                    val name = serviceInfo.serviceName ?: return
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        val cb = activeInfoCallbacks.remove(name) as? NsdManager.ServiceInfoCallback
                        if (cb != null) {
                            try {
                                nsdManager.unregisterServiceInfoCallback(cb)
                            } catch (_: Exception) {
                            }
                        }
                    }
                    serverMap.remove(name)
                    publishServers()
                }
            }

            discoveryListener = listener
            try {
                nsdManager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
            } catch (_: Exception) {
                discoveryListener = null
                _isDiscovering.value = false
                releaseMulticastLock()
            }
        }
    }

    fun restart() {
        stop()
        start()
    }

    fun stop() {
        synchronized(lock) {
            val listener = discoveryListener
            discoveryListener = null
            _isDiscovering.value = false
            resolveQueue.clear()
            isResolvingLegacy = false

            if (listener != null) {
                try {
                    nsdManager.stopServiceDiscovery(listener)
                } catch (_: Exception) {
                }
            }

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                activeInfoCallbacks.values.forEach { raw ->
                    val cb = raw as? NsdManager.ServiceInfoCallback
                    if (cb != null) {
                        try {
                            nsdManager.unregisterServiceInfoCallback(cb)
                        } catch (_: Exception) {
                        }
                    }
                }
            }
            activeInfoCallbacks.clear()
            releaseMulticastLock()
        }
    }

    private fun releaseMulticastLock() {
        try {
            if (multicastLock?.isHeld == true) {
                multicastLock?.release()
            }
        } catch (_: Exception) {
        }
        multicastLock = null
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun registerModernCallback(serviceInfo: NsdServiceInfo) {
        val name = serviceInfo.serviceName ?: return
        if (activeInfoCallbacks.containsKey(name)) return

        val callback = object : NsdManager.ServiceInfoCallback {
            override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                activeInfoCallbacks.remove(name)
            }

            override fun onServiceUpdated(updated: NsdServiceInfo) {
                val ipv4 = updated.hostAddresses
                    .filterIsInstance<Inet4Address>()
                    .firstOrNull { !it.isLoopbackAddress && !it.isLinkLocalAddress }
                    ?.hostAddress ?: return
                val port = updated.port
                if (port <= 0) return

                val txtName = updated.attributes["name"]?.decodeToString()?.trim()
                    ?.takeIf { it.isNotEmpty() }
                val serviceName = updated.serviceName ?: name
                serverMap[serviceName] = DiscoveredServer(
                    serviceName = serviceName,
                    displayName = txtName ?: serviceName,
                    host = ipv4,
                    port = port,
                )
                publishServers()
            }

            override fun onServiceLost() {
                serverMap.remove(name)
                publishServers()
            }

            override fun onServiceInfoCallbackUnregistered() {
                activeInfoCallbacks.remove(name)
            }
        }

        activeInfoCallbacks[name] = callback
        try {
            nsdManager.registerServiceInfoCallback(serviceInfo, callbackExecutor, callback)
        } catch (_: Exception) {
            activeInfoCallbacks.remove(name)
        }
    }

    @Suppress("DEPRECATION")
    private fun enqueueLegacyResolve(serviceInfo: NsdServiceInfo) {
        synchronized(lock) {
            resolveQueue.addLast(serviceInfo)
            if (!isResolvingLegacy) {
                drainLegacyQueueLocked()
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun drainLegacyQueueLocked() {
        val next = resolveQueue.removeFirstOrNull()
        if (next == null) {
            isResolvingLegacy = false
            return
        }
        isResolvingLegacy = true
        try {
            nsdManager.resolveService(
                next,
                object : NsdManager.ResolveListener {
                    override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) {
                        synchronized(lock) { drainLegacyQueueLocked() }
                    }

                    override fun onServiceResolved(resolved: NsdServiceInfo) {
                        val addr = resolved.host
                        val ipv4 = (addr as? Inet4Address)?.hostAddress
                        val port = resolved.port
                        if (!ipv4.isNullOrBlank() && port > 0) {
                            val txtName = resolved.attributes["name"]?.decodeToString()?.trim()
                                ?.takeIf { it.isNotEmpty() }
                            val serviceName = resolved.serviceName ?: ipv4
                            serverMap[serviceName] = DiscoveredServer(
                                serviceName = serviceName,
                                displayName = txtName ?: serviceName,
                                host = ipv4,
                                port = port,
                            )
                            publishServers()
                        }
                        synchronized(lock) { drainLegacyQueueLocked() }
                    }
                },
            )
        } catch (_: Exception) {
            isResolvingLegacy = false
        }
    }

    private fun publishServers() {
        _servers.value = serverMap.values.sortedBy { it.displayName.lowercase() }
    }
}
