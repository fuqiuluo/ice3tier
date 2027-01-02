package net.ice3tier.mobile

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.os.Build
import kotlinx.coroutines.*

/** 浏览器在前台时给当前授权任务留出运行时间。任务参数不携带任何授权信息。 */
class EnrollmentJob : JobService() {
    private var observer: Job? = null

    override fun onStartJob(params: JobParameters): Boolean {
        observer = CoroutineScope(Dispatchers.Main).launch {
            try {
                while (Core.call(this@EnrollmentJob).pairing != null) delay(1000)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Core.call 已更新界面状态和错误。
            } finally {
                if (isActive) jobFinished(params, false)
            }
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        observer?.cancel()
        // 停止观察不会中断 Rust 正在提交的注册。返回前台也会重新读取结果。
        return false
    }

    companion object {
        private const val ID = 102

        fun schedule(context: Context) {
            val scheduler = context.getSystemService(JobScheduler::class.java)
            fun job() = JobInfo.Builder(ID, ComponentName(context, EnrollmentJob::class.java))
            // Rust 已经开始轮询。没有加急配额时，降为普通任务。
            if (Build.VERSION.SDK_INT >= 31 &&
                scheduler.schedule(job().setExpedited(true).build()) == JobScheduler.RESULT_SUCCESS
            ) return
            scheduler.schedule(job().setOverrideDeadline(0).build())
        }
    }
}
