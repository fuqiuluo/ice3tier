package net.ice3tier.mobile

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper

/** 启动时检查所有底层网络，后续在主线程处理 Wi-Fi、蜂窝和有线网络变更。 */
internal class NetworkGuard(
    private val manager: ConnectivityManager,
    private val range: Ipv4Range,
    private val onConflict: () -> Unit,
) : ConnectivityManager.NetworkCallback() {
    private var watching = false

    private fun overlaps(properties: LinkProperties): Boolean {
        if (properties.linkAddresses.any { range.overlaps(it.address, it.prefixLength) }) return true
        return properties.routes.any {
            val destination = it.destination
            // 默认路由和拆成两个 /1 的默认路由都不代表实际占用的子网。
            destination.prefixLength > 1 && range.overlaps(destination.address, destination.prefixLength)
        }
    }

    @Suppress("DEPRECATION") // API 26+ 的同步快照，用于在 establish 前检查包括非默认网络在内的底层链路。
    fun start(): Boolean {
        val request = NetworkRequest.Builder()
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_TRUSTED)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build()
        manager.registerNetworkCallback(request, this, Handler(Looper.getMainLooper()))
        watching = true
        return manager.allNetworks.none { network ->
            val caps = manager.getNetworkCapabilities(network)
            caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) == true &&
                manager.getLinkProperties(network)?.let(::overlaps) == true
        }
    }

    override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
        if (watching && overlaps(linkProperties)) onConflict()
    }

    fun stop() {
        if (!watching) return
        watching = false
        manager.unregisterNetworkCallback(this)
    }
}
