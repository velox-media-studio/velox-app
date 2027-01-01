package io.github.veloxmediastudio.velox.core

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import io.github.veloxmediastudio.velox.data.model.NearbyServer
import io.github.veloxmediastudio.velox.data.model.SourceKind
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

interface NearbyDiscoveryClient {
    fun discover(): Flow<List<NearbyServer>>
}

object EmptyNearbyDiscoveryClient : NearbyDiscoveryClient {
    override fun discover(): Flow<List<NearbyServer>> = kotlinx.coroutines.flow.flowOf(emptyList())
}

/**
 * Discovers SMB and WebDAV servers on the local network via Android NsdManager
 * (`_smb._tcp.`, `_webdav._tcp.`, `_webdavs._tcp.`), matching iOS BonjourNetwork.
 */
class AndroidNsdDiscovery(private val context: Context) : NearbyDiscoveryClient {
    override fun discover(): Flow<List<NearbyServer>> = callbackFlow {
        val appContext = context.applicationContext
        val nsd = appContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
        if (nsd == null) {
            trySend(emptyList())
            close()
            return@callbackFlow
        }

        val wifi = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        val multicastLock = runCatching {
            wifi?.createMulticastLock("velox-nsd")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        }.getOrNull()

        val lock = ReentrantLock()
        val found = linkedMapOf<String, NearbyServer>()
        val listeners = mutableListOf<NsdManager.DiscoveryListener>()

        fun emitSnapshot() {
            val snapshot = lock.withLock { found.values.toList() }
            trySend(snapshot)
        }

        val serviceTypes = listOf(
            Triple("_smb._tcp.", SourceKind.Smb, false),
            Triple("_webdav._tcp.", SourceKind.Webdav, false),
            Triple("_webdavs._tcp.", SourceKind.Webdav, true),
        )

        for ((serviceType, kind, secure) in serviceTypes) {
            val listener = object : NsdManager.DiscoveryListener {
                override fun onDiscoveryStarted(regType: String) {}
                override fun onDiscoveryStopped(serviceType: String) {}
                override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {}
                override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}

                override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                    val key = "${serviceType}:${serviceInfo.serviceName}"
                    lock.withLock {
                        found.putIfAbsent(
                            key,
                            NearbyServer(
                                id = key,
                                name = serviceInfo.serviceName,
                                kind = kind,
                                host = null,
                                port = null,
                                secure = secure,
                            ),
                        )
                    }
                    emitSnapshot()
                    @Suppress("DEPRECATION")
                    runCatching {
                        nsd.resolveService(
                            serviceInfo,
                            object : NsdManager.ResolveListener {
                                override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) {}
                                override fun onServiceResolved(info: NsdServiceInfo) {
                                    @Suppress("DEPRECATION")
                                    val hostAddress = info.host?.hostAddress
                                    val path = info.attributes["path"]?.let { String(it, Charsets.UTF_8) }.orEmpty()
                                    lock.withLock {
                                        found[key] = NearbyServer(
                                            id = key,
                                            name = info.serviceName,
                                            kind = kind,
                                            host = hostAddress,
                                            port = info.port.takeIf { it > 0 },
                                            path = path,
                                            secure = secure,
                                        )
                                    }
                                    emitSnapshot()
                                }
                            },
                        )
                    }
                }

                override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                    val key = "${serviceType}:${serviceInfo.serviceName}"
                    lock.withLock { found.remove(key) }
                    emitSnapshot()
                }
            }
            listeners.add(listener)
            runCatching { nsd.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, listener) }
        }

        awaitClose {
            for (listener in listeners) {
                runCatching { nsd.stopServiceDiscovery(listener) }
            }
            runCatching { multicastLock?.release() }
        }
    }
}
