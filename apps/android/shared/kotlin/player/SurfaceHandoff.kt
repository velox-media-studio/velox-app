package io.github.veloxmediastudio.velox.player

import java.util.concurrent.ExecutionException
import java.util.concurrent.ExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * Which surface the player should be drawing into. A surface that is destroyed
 * after its replacement was offered must not take the replacement with it.
 */
class SurfaceLease<T : Any> {
    @Volatile
    var current: T? = null
        private set

    @Synchronized
    fun offer(surface: T) {
        current = surface
    }

    /** Whether [surface] was the current one, which is then given up. */
    @Synchronized
    fun release(surface: T): Boolean {
        if (current !== surface) return false
        current = null
        return true
    }

    fun isCurrent(surface: T): Boolean = current === surface
}

/**
 * Queues [task] and waits for it and for everything queued before it. False
 * when that takes longer than [timeoutMs] or the task fails; a task that is
 * late still runs.
 */
fun ExecutorService.runAndWait(timeoutMs: Long, task: () -> Unit): Boolean {
    val done = submit(Runnable { task() })
    return try {
        done.get(timeoutMs, TimeUnit.MILLISECONDS)
        true
    } catch (_: TimeoutException) {
        false
    } catch (_: ExecutionException) {
        false
    } catch (_: InterruptedException) {
        Thread.currentThread().interrupt()
        false
    }
}

/** Lets something through at most once every [intervalMs]. */
class LogInterval(private val intervalMs: Long) {
    private var lastMs: Long? = null

    fun allow(nowMs: Long): Boolean {
        val last = lastMs
        if (last != null && nowMs - last < intervalMs) return false
        lastMs = nowMs
        return true
    }
}

/**
 * Side margin of the bottom controls: [base], or more where a system inset
 * reaches further, plus [clearance] beyond that inset. All in one unit.
 */
fun bottomControlsMargin(base: Float, clearance: Float, vararg insets: Float): Float {
    val widest = insets.maxOrNull() ?: 0f
    return if (widest > 0f) maxOf(base, widest + clearance) else base
}
