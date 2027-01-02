package net.ice3tier.mobile

import android.content.Context
import android.os.Build
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

internal object Native {
    init { System.loadLibrary("i3t_mobile") }
    external fun call(context: Context, root: String, action: String, value: String, model: String, locale: String, fd: Int): String
}

data class Device(
    val id: String, val name: String, val ip: String, val outbound: Boolean,
    val vnet: Boolean, val path: String, val routeKey: String, val latency: Int?
)

data class PingResult(val outcome: String, val rttMs: Double?, val routeKey: String?)

data class Pairing(
    val code: String, val url: String, val verificationUrl: String,
    val fingerprint: String, val device: String, val submitting: Boolean
)

data class Snapshot(
    val network: String = "", val device: String = "", val ip: String = "",
    val cidr: String = "", val prefix: Int = 0, val mtu: Int = 1280,
    val running: Boolean = false, val online: Boolean = false,
    val pairing: Pairing? = null, val pending: Boolean = false,
    val peers: List<Device> = emptyList(), val up: Long = 0, val down: Long = 0,
) {
    val joined get() = ip.isNotBlank()

    companion object {
        fun parse(data: JSONObject): Snapshot {
            val pairing = data.optJSONObject("pairing")?.let {
                Pairing(it.getString("code"), it.getString("url"), it.getString("verificationUrl"),
                    it.getString("fingerprint"), it.getString("device"), it.optBoolean("submitting"))
            }
            val peers = data.optJSONArray("peers")
            return Snapshot(
                data.optString("network"), data.optString("device"), data.optString("ip"),
                data.optString("cidr"), data.optInt("prefix"), data.optInt("mtu", 1280),
                data.optBoolean("running"), data.optBoolean("online"), pairing, data.optBoolean("pending"),
                List(peers?.length() ?: 0) { i ->
                    val p = peers!!.getJSONObject(i)
                    val route = p.optJSONObject("route")
                    Device(p.getString("id"), p.getString("name"), p.getString("ip"), p.getBoolean("outbound"),
                        p.getBoolean("vnet"), route?.optString("via") ?: "none", route?.toString().orEmpty(),
                        p.optInt("rtt", -1).takeIf { it >= 0 })
                }.sortedBy { it.name.lowercase() }, data.optLong("up"), data.optLong("down")
            )
        }
    }
}

object Core {
    // Activity 与 VpnService 共用同一个节点，阻塞式 JNI 调用不占用主线程。
    val worker = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
    val snapshot = MutableStateFlow<Snapshot?>(null)
    val error = MutableStateFlow<String?>(null)
    val switching = MutableStateFlow(false)

    private fun invoke(context: Context, action: String, value: String = "", fd: Int = -1): JSONObject {
        val app = context.applicationContext
        val root = File(app.noBackupFilesDir, "node").absolutePath
        val locale = context.resources.configuration.locales[0].toLanguageTag()
        val json = JSONObject(Native.call(app, root, action, value, Build.MODEL, locale, fd))
        if (json.has("error")) throw IllegalStateException(json.getString("error"))
        return json
    }

    suspend fun call(context: Context, action: String = "status", value: String = "", fd: Int = -1) =
        withContext(worker) {
            try {
                Snapshot.parse(invoke(context, action, value, fd)).also { snapshot.value = it }
            } catch (e: Exception) {
                error.value = e.message
                // 首次注册可能已提交但未能收到回执，重新加载后让用户核实。
                if (action != "status" || snapshot.value?.pairing != null) {
                    snapshot.value = runCatching { Snapshot.parse(invoke(context, "status")) }.getOrNull()
                }
                if (snapshot.value == null) snapshot.value = Snapshot()
                throw e
            }
        }

    suspend fun ping(context: Context, nodeId: String): PingResult = withContext(worker) {
        // 只在发起和读取结果时占用 worker，等包期间允许 stop 和状态查询。
        val id = invoke(context, "ping", nodeId).getLong("id").toString()
        try {
            var reply: JSONObject
            do {
                delay(100)
                reply = invoke(context, "ping_result", id)
            } while (reply.optBoolean("waiting"))
            val outcome = if (reply.optBoolean("cancelled")) "cancelled" else reply.getString("outcome")
            PingResult(outcome, reply.optLong("rttUs", -1).takeIf { it >= 0 }?.div(1000.0), reply.optJSONObject("route")?.toString())
        } finally {
            // 即使用户直接关闭了详情页，也只取消这一轮探测。
            invoke(context, "ping_cancel", id)
        }
    }
}
