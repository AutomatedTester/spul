package dev.spul.checkout

import okhttp3.Dispatcher
import okhttp3.OkHttpClient
import java.util.concurrent.AbstractExecutorService
import java.util.concurrent.TimeUnit

/**
 * Robolectric does not wait for work on other threads. So here a request is
 * made and answered at once, on the thread that asks: a step is over with
 * its answer.
 */
fun client(): OkHttpClient = OkHttpClient.Builder().dispatcher(Dispatcher(AtOnce())).build()

/** There is no screen here. */
fun picture(@Suppress("UNUSED_PARAMETER") name: String) {}

private class AtOnce : AbstractExecutorService() {
    override fun execute(work: Runnable) = work.run()
    override fun shutdown() {}
    override fun shutdownNow(): List<Runnable> = emptyList()
    override fun isShutdown() = false
    override fun isTerminated() = false
    override fun awaitTermination(timeout: Long, unit: TimeUnit) = true
}
