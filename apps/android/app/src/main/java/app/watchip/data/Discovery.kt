package app.watchip.data

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.util.concurrent.Executors

/**
 * Finds Watchip servers on the home network while the server picker is
 * open (docs/connecting.md, section 4): DNS-SD announcements, and a sweep of
 * port 8460 on the device's own /24 for servers in Docker, whose
 * announcements don't leave the container. Every find is confirmed with
 * `GET /api/server`.
 */
class Discovery(private val context: Context, private val connector: Connector) {
    /** Runs until cancelled, calling [onFound] for each server (maybe more than once). */
    suspend fun run(onFound: suspend (Probe.Found) -> Unit) = coroutineScope {
        launch { announcements(onFound) }
        launch { sweep(onFound) }
    }

    private suspend fun sweep(onFound: suspend (Probe.Found) -> Unit) = coroutineScope {
        val own = homeAddress() ?: return@coroutineScope
        val bytes = own.address
        val limit = Semaphore(32)
        for (n in 1..254) {
            if (n == (bytes[3].toInt() and 0xff)) continue
            val host = "${bytes[0].toInt() and 0xff}.${bytes[1].toInt() and 0xff}.${bytes[2].toInt() and 0xff}.$n"
            val base = "http://$host:$DEFAULT_PORT".toHttpUrlOrNull() ?: continue
            launch(Dispatchers.IO) {
                limit.withPermit {
                    val probe = connector.probe(base, connector.sweepClient)
                    if (probe is Probe.Found) onFound(probe)
                }
            }
        }
    }

    /** The device's IPv4 address on Wi-Fi or Ethernet; null on mobile data. */
    private fun homeAddress(): Inet4Address? {
        val connectivity = context.getSystemService(ConnectivityManager::class.java) ?: return null
        val network = connectivity.activeNetwork ?: return null
        val capabilities = connectivity.getNetworkCapabilities(network) ?: return null
        val home = capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
        if (!home) return null
        return connectivity.getLinkProperties(network)?.linkAddresses
            ?.map { it.address }
            ?.filterIsInstance<Inet4Address>()
            ?.firstOrNull { !it.isLoopbackAddress && !it.isLinkLocalAddress }
    }

    private suspend fun announcements(onFound: suspend (Probe.Found) -> Unit) {
        val nsd = context.getSystemService(NsdManager::class.java) ?: return
        val found = kotlinx.coroutines.channels.Channel<NsdServiceInfo>(capacity = 64)
        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) = Unit
            override fun onDiscoveryStopped(serviceType: String) = Unit
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                Log.i(TAG, "DNS-SD discovery failed to start: $errorCode")
                found.close()
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = Unit
            override fun onServiceFound(info: NsdServiceInfo) {
                found.trySend(info)
            }

            override fun onServiceLost(info: NsdServiceInfo) = Unit
        }
        try {
            nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
            coroutineScope {
                for (info in found) {
                    val (host, port) = resolve(nsd, info) ?: continue
                    launch(Dispatchers.IO) {
                        val literal = if (host is Inet6Address) "[${host.hostAddress?.substringBefore('%')}]" else host.hostAddress
                        val base = "http://$literal:$port".toHttpUrlOrNull() ?: return@launch
                        val probe = connector.probe(base)
                        if (probe is Probe.Found) onFound(probe)
                    }
                }
            }
        } finally {
            runCatching { nsd.stopServiceDiscovery(listener) }
        }
    }

    /** Older Android resolves one service at a time. */
    private val resolving = Mutex()

    private suspend fun resolve(nsd: NsdManager, info: NsdServiceInfo): Pair<InetAddress, Int>? =
        resolving.withLock {
            withTimeoutOrNull(5_000) {
                val result = CompletableDeferred<Pair<InetAddress, Int>?>()
                if (Build.VERSION.SDK_INT >= 34) {
                    val executor = Executors.newSingleThreadExecutor()
                    val callback = object : NsdManager.ServiceInfoCallback {
                        override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                            result.complete(null)
                        }

                        override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                            val address = serviceInfo.hostAddresses.firstOrNull { it is Inet4Address }
                                ?: serviceInfo.hostAddresses.firstOrNull()
                            if (address != null) result.complete(address to serviceInfo.port)
                        }

                        override fun onServiceLost() = Unit
                        override fun onServiceInfoCallbackUnregistered() = Unit
                    }
                    nsd.registerServiceInfoCallback(info, executor, callback)
                    try {
                        result.await()
                    } finally {
                        runCatching { nsd.unregisterServiceInfoCallback(callback) }
                        executor.shutdown()
                    }
                } else {
                    @Suppress("DEPRECATION")
                    nsd.resolveService(info, object : NsdManager.ResolveListener {
                        override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                            result.complete(null)
                        }

                        override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                            @Suppress("DEPRECATION")
                            val host = serviceInfo.host
                            result.complete(host?.let { it to serviceInfo.port })
                        }
                    })
                    result.await()
                }
            }
        }

    private companion object {
        const val SERVICE_TYPE = "_watchip._tcp"
        const val TAG = "Discovery"
    }
}
