package net.ice3tier.mobile

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.edit
import com.facebook.react.ReactActivity
import com.facebook.react.defaults.DefaultNewArchitectureEntryPoint.fabricEnabled
import com.facebook.react.defaults.DefaultReactActivityDelegate

class MainActivity : ReactActivity() {
    override fun getMainComponentName() = "Ice3tier"
    override fun createReactActivityDelegate() =
        DefaultReactActivityDelegate(this, mainComponentName, fabricEnabled)

    private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        // Notification permission is optional, VPN consent is not.
        startTunnel()
    }
    private val permission = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (it.resultCode == Activity.RESULT_OK) afterConsent()
        else failed(getString(R.string.vpn_denied))
    }

    fun setConnected(enabled: Boolean) {
        val state = Core.snapshot.value ?: return
        if (!state.joined || state.running == enabled || !Core.switching.compareAndSet(false, true)) return
        Core.error.value = null
        runCatching {
            if (enabled) {
                val consent = VpnService.prepare(this)
                if (consent != null) permission.launch(consent) else afterConsent()
            } else {
                startService(Intent(this, TunnelService::class.java).setAction(TunnelService.STOP))
            }
        }.onFailure { failed(it.message) }
    }

    private fun afterConsent() {
        val prefs = getSharedPreferences("permissions", MODE_PRIVATE)
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
            !prefs.getBoolean("asked_notifications", false)
        ) {
            prefs.edit { putBoolean("asked_notifications", true) }
            notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else startTunnel()
    }

    private fun startTunnel() {
        // 等待通知弹窗时用户可能撤销 VPN 权限。下次手动连接再申请，避免循环弹窗。
        try {
            if (VpnService.prepare(this) != null) {
                failed(getString(R.string.vpn_denied))
                return
            }
            startForegroundService(Intent(this, TunnelService::class.java))
        } catch (_: RuntimeException) {
            failed(getString(R.string.vpn_start_failed))
        }
    }

    private fun failed(message: String?) {
        Core.error.value = message ?: getString(R.string.vpn_denied)
        Core.switching.value = false
    }
}
