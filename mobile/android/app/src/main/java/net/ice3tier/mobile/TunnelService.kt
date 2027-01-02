package net.ice3tier.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.net.ConnectivityManager
import android.net.VpnService
import android.system.OsConstants
import kotlinx.coroutines.*
import java.net.Inet4Address
import java.net.InetAddress

class TunnelService : VpnService() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val notifications by lazy { getSystemService(NotificationManager::class.java) }
    private var tunnel: Job? = null
    private var networks: NetworkGuard? = null
    private var stopping = false

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            shutdown()
            return START_NOT_STICKY
        }
        if (tunnel != null || stopping) return START_NOT_STICKY
        // 系统在服务提升为前台时再次检查 VPN 资格，Activity 的授权结果不能保证这一步成功。
        try {
            notifications.createNotificationChannel(
                NotificationChannel(CHANNEL, getString(R.string.channel), NotificationManager.IMPORTANCE_LOW)
            )
            startForeground(ID, notification(getString(R.string.connecting)))
        } catch (e: RuntimeException) {
            // 此时还没有网卡和 Rust 节点，无需等待 worker，立即结束这次启动。
            stopping = true
            scope.cancel()
            Core.error.value = getString(if (e is SecurityException) R.string.vpn_denied else R.string.vpn_start_failed)
            stopSelf()
            Core.switching.value = false
            return START_NOT_STICKY
        }
        Core.switching.value = true
        tunnel = scope.launch {
            try {
                val state = Core.call(this@TunnelService)
                check(state.joined && !state.running) { getString(R.string.not_joined) }
                // 只接管组网网段。排除本应用，保证 Core 的控制连接、UDP 与 TCP 中继都走物理网络。
                check(state.prefix in 1..32) { getString(R.string.invalid_route) }
                val range = Ipv4Range(InetAddress.getByName(state.cidr) as Inet4Address, state.prefix)
                val conflict = getString(R.string.overlap, "${state.cidr}/${state.prefix}")
                val guard = NetworkGuard(getSystemService(ConnectivityManager::class.java), range) {
                    Core.error.value = conflict
                    shutdown()
                }
                networks = guard
                check(guard.start()) { conflict }
                val vpn = Builder()
                    .setSession(state.network)
                    .setMtu(state.mtu)
                    .addAddress(state.ip, 32)
                    .addRoute(state.cidr, state.prefix)
                    .allowFamily(OsConstants.AF_INET6)
                    .addDisallowedApplication(packageName)
                    .setConfigureIntent(openApp())
                    .establish() ?: error(getString(R.string.vpn_denied))
                var current = vpn.use { Core.call(this@TunnelService, "start", fd = it.fd) }
                Core.switching.value = false
                var shown = ""
                while (current.running) {
                    val status = getString(if (current.online) R.string.connected else R.string.reconnecting)
                    val text = "${current.network} · ${current.ip} · $status"
                    if (shown != text) {
                        notifications.notify(ID, notification(text))
                        shown = text
                    }
                    delay(2500)
                    current = Core.call(this@TunnelService)
                }
                shutdown()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Core.error.value = e.message ?: getString(R.string.vpn_denied)
                shutdown()
            }
        }
        return START_NOT_STICKY
    }

    override fun onRevoke() {
        scope.launch { shutdown() }
    }

    // Android 在隧道存活时会一直绑定 VpnService。必须先关网卡，等 onDestroy 会死锁。
    private fun shutdown() {
        if (stopping) return
        stopping = true
        networks?.stop()
        networks = null
        scope.cancel()
        Core.switching.value = true
        // 与正在执行的 start 串行，系统撤销授权时也会释放 Rust 持有的网卡副本。
        CoroutineScope(Core.worker).launch {
            try {
                Core.call(this@TunnelService, "stop")
            } catch (_: Exception) {
                // Core 已发布错误。
            } finally {
                withContext(Dispatchers.Main) {
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                    Core.switching.value = false
                }
            }
        }
    }

    override fun onDestroy() {
        shutdown()
        super.onDestroy()
    }

    private fun openApp() = PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
    )

    private fun notification(text: String): Notification {
        val stop = PendingIntent.getService(this, 1,
            Intent(this, TunnelService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_vpn).setContentTitle("ice3tier").setContentText(text)
            .setContentIntent(openApp()).setOngoing(true).setOnlyAlertOnce(true)
            .addAction(Notification.Action.Builder(null, getString(R.string.disconnect), stop).build())
            .build()
    }

    companion object {
        const val STOP = "net.ice3tier.mobile.STOP"
        private const val CHANNEL = "tunnel"
        private const val ID = 101
    }
}
