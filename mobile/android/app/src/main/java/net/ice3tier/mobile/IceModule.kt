package net.ice3tier.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.os.Build
import android.widget.Toast
import androidx.core.net.toUri
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.LifecycleEventListener
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.common.LifecycleState
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.combine

/** The UI observes the process-wide node. Destroying a React surface must not stop its VPN. */
class IceModule(private val context: ReactApplicationContext) : NativeIce3tierSpec(context), LifecycleEventListener {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var observer: Job? = null
    private var probe: Job? = null
    private var subscribed = false

    override fun initialize() {
        super.initialize()
        context.addLifecycleEventListener(this)
    }

    override fun invalidate() {
        context.removeLifecycleEventListener(this)
        scope.cancel()
        super.invalidate()
    }

    private fun state(s: Snapshot) = Arguments.makeNativeMap(mapOf(
        "locale" to context.resources.configuration.locales[0].toLanguageTag(),
        "network" to s.network, "device" to s.device, "ip" to s.ip,
        "route" to "${s.cidr}/${s.prefix}", "up" to s.up.toDouble(), "down" to s.down.toDouble(),
        "running" to s.running, "online" to s.online, "pending" to s.pending,
        "switching" to Core.switching.value, "error" to Core.error.value,
        "pairing" to s.pairing?.let {
            mapOf("code" to it.code, "device" to it.device, "verificationUrl" to it.verificationUrl,
                "fingerprint" to it.fingerprint, "submitting" to it.submitting)
        },
        "peers" to s.peers.map {
            mapOf("id" to it.id, "name" to it.name, "ip" to it.ip, "outbound" to it.outbound,
                "vnet" to it.vnet, "path" to it.path, "routeKey" to it.routeKey, "latency" to it.latency)
        }
    ))

    // Pausing React never pauses the native enrollment job or VPN service.
    override fun onHostPause() {
        observer?.cancel()
        observer = null
    }

    override fun onHostDestroy() {
        onHostPause()
        probe?.cancel()
    }

    override fun onHostResume() = observeIfActive()

    private fun observeIfActive() {
        if (!subscribed || observer != null || context.lifecycleState != LifecycleState.RESUMED) return
        observer = scope.launch {
            combine(Core.snapshot, Core.switching, Core.error) { snapshot, _, _ -> snapshot }
                .collect { snapshot ->
                    if (snapshot != null) {
                        if (!snapshot.running) probe?.cancel()
                        emitOnState(state(snapshot))
                    }
                }
        }
    }

    override fun refresh(promise: Promise) {
        scope.launch {
            subscribed = true
            observeIfActive()
            if (Core.snapshot.value?.running != true && !Core.switching.value) {
                // Core.call publishes errors and restores the latest readable state.
                runCatching { Core.call(context) }
            }
            promise.resolve(state(Core.snapshot.value ?: Snapshot()))
        }
    }

    private fun command(action: String, promise: Promise, value: String = "") {
        scope.launch {
            Core.error.value = null
            try {
                val next = Core.call(context, action, value)
                if (action == "login" && next.pairing != null) EnrollmentJob.schedule(context)
                promise.resolve(null)
            } catch (e: Exception) {
                Core.error.value = e.message
                promise.reject("E_NODE", e.message)
            }
        }
    }

    override fun login(address: String, promise: Promise) = command("login", promise, address)
    override fun join(token: String, promise: Promise) = command("join", promise, token)
    override fun cancel(promise: Promise) = command("cancel", promise)
    override fun recover(promise: Promise) = command("recover", promise)
    override fun leave(promise: Promise) = command("leave", promise)

    override fun clearError() {
        Core.error.value = null
    }

    override fun openBrowser() {
        scope.launch {
            val url = Core.snapshot.value?.pairing?.url ?: return@launch
            runCatching {
                val intent = Intent(Intent.ACTION_VIEW, url.toUri()).addCategory(Intent.CATEGORY_BROWSABLE)
                checkNotNull(context.currentActivity).startActivity(intent)
            }.onFailure { Core.error.value = context.getString(R.string.no_browser) }
        }
    }

    override fun setConnected(enabled: Boolean) {
        scope.launch { (context.currentActivity as? MainActivity)?.setConnected(enabled) }
    }

    override fun copyAddress(ip: String) {
        scope.launch {
            context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("IP", ip))
            if (Build.VERSION.SDK_INT < 33) Toast.makeText(context, R.string.copied, Toast.LENGTH_SHORT).show()
        }
    }

    override fun ping(nodeId: String, promise: Promise) {
        scope.launch {
            probe?.cancel()
            probe = launch {
                try {
                    val result = Core.ping(context, nodeId)
                    promise.resolve(Arguments.makeNativeMap(mapOf(
                        "outcome" to result.outcome, "rttMs" to result.rttMs, "routeKey" to result.routeKey
                    )))
                } catch (e: CancellationException) {
                    promise.resolve(Arguments.makeNativeMap(mapOf("outcome" to "cancelled", "rttMs" to null, "routeKey" to null)))
                    throw e
                } catch (e: Exception) {
                    promise.reject("E_PING", e.message)
                }
            }
        }
    }

    override fun cancelPing() {
        scope.launch { probe?.cancel() }
    }
}
