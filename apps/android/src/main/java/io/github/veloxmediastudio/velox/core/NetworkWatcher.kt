package io.github.veloxmediastudio.velox.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

data class NetworkSignature(
    val reachable: Boolean,
    val transports: Set<Int>,
    val metered: Boolean,
)

/** Filters redundant network callbacks before notifying the Rust core. */
class NetworkChangeFilter {
    private var last: NetworkSignature? = null

    data class Decision(
        val meteredChanged: Boolean,
        val connectivityChanged: Boolean,
    )

    fun observe(signature: NetworkSignature): Decision {
        val prev = last
        last = signature
        if (prev == null) {
            return Decision(meteredChanged = true, connectivityChanged = false)
        }
        val meteredChanged = prev.metered != signature.metered
        val connectivityChanged = prev.reachable != signature.reachable || prev.transports != signature.transports
        return Decision(meteredChanged = meteredChanged, connectivityChanged = connectivityChanged)
    }
}

/**
 * Watches Android network transitions via ConnectivityManager and informs CoreHost
 * (immediate metered flag updates; 1s debounced connectivity change notifications).
 */
class NetworkWatcher(
    context: Context,
    private val scope: CoroutineScope,
    private val onMeteredChanged: (Boolean) -> Unit,
    private val onNetworkChanged: () -> Unit,
) {
    private val cm = context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private val filter = NetworkChangeFilter()
    private var debounceJob: Job? = null
    private var registered = false

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = handleCurrentState()
        override fun onLost(network: Network) = handleCurrentState()
        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) = handleCurrentState()
    }

    fun start() {
        val manager = cm ?: return
        if (registered) return
        handleCurrentState()
        runCatching {
            manager.registerDefaultNetworkCallback(callback)
            registered = true
        }
    }

    fun stop() {
        debounceJob?.cancel()
        debounceJob = null
        if (registered) {
            runCatching { cm?.unregisterNetworkCallback(callback) }
            registered = false
        }
    }

    private fun handleCurrentState() {
        val sig = currentSignature()
        val decision = filter.observe(sig)
        if (decision.meteredChanged) {
            onMeteredChanged(sig.metered)
        }
        if (decision.connectivityChanged) {
            debounceJob?.cancel()
            debounceJob = scope.launch {
                delay(1_000L)
                onNetworkChanged()
            }
        }
    }

    private fun currentSignature(): NetworkSignature {
        val manager = cm ?: return NetworkSignature(reachable = false, transports = emptySet(), metered = false)
        val active = manager.activeNetwork ?: return NetworkSignature(false, emptySet(), false)
        val caps = manager.getNetworkCapabilities(active) ?: return NetworkSignature(false, emptySet(), false)
        val reachable = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        val transports = buildSet {
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) add(NetworkCapabilities.TRANSPORT_WIFI)
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) add(NetworkCapabilities.TRANSPORT_ETHERNET)
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) add(NetworkCapabilities.TRANSPORT_CELLULAR)
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) add(NetworkCapabilities.TRANSPORT_VPN)
        }
        val metered = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
        return NetworkSignature(reachable = reachable, transports = transports, metered = metered)
    }
}
