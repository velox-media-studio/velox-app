package io.github.veloxmediastudio.velox.player

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * The one thread player calls run on, in order. A call into the playback library
 * that does not return would hold every call behind it, so a close is given
 * [limitMs]: past that the thread is left behind, [onAbandoned] drops what it
 * held, and what was still queued runs on a new thread.
 *
 * [onStarted] sets up the repeating work of each thread.
 */
class PlayerLane(
    private val name: String,
    private val limitMs: Long,
    private val onAbandoned: () -> Unit,
    private val onStarted: (ScheduledExecutorService) -> Unit = {},
) {
    /** A task that has not started. A thread pool's own queued wrappers die with it. */
    private class Job(val task: () -> Unit)

    private val watchdog = newThread("$name-watch")
    private val waiting = LinkedHashSet<Job>()
    private var executor = newThread(name).also(onStarted)

    @Synchronized
    fun execute(task: () -> Unit) {
        executor.execute(runnable(queued(task)))
    }

    @Synchronized
    fun schedule(delayMs: Long, task: () -> Unit) {
        executor.schedule(runnable(queued(task)), delayMs, TimeUnit.MILLISECONDS)
    }

    /**
     * Queues [task] and waits for it and for everything queued before it. False
     * when that takes longer than [timeoutMs] or the task fails; a task that is
     * late still runs.
     */
    fun runAndWait(timeoutMs: Long, task: () -> Unit): Boolean {
        val done = CountDownLatch(1)
        var succeeded = false
        execute {
            try {
                task()
                succeeded = true
            } finally {
                done.countDown()
            }
        }
        return try {
            done.await(timeoutMs, TimeUnit.MILLISECONDS) && succeeded
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            false
        }
    }

    /** Queues [task], which closes something, and returns at once. */
    @Synchronized
    fun close(task: () -> Unit) {
        val owner = executor
        val done = owner.submit(runnable(queued(task)))
        watchdog.schedule(Runnable { if (!done.isDone) abandon(owner) }, limitMs, TimeUnit.MILLISECONDS)
    }

    private fun queued(task: () -> Unit): Job = Job(task).also { waiting.add(it) }

    private fun runnable(job: Job) = Runnable {
        if (synchronized(this) { waiting.remove(job) }) job.task()
    }

    @Synchronized
    private fun abandon(stuck: ScheduledExecutorService) {
        if (executor !== stuck) return
        // Interrupting does not stop a native call; the thread ends when that returns.
        stuck.shutdownNow()
        onAbandoned()
        executor = newThread(name).also(onStarted)
        waiting.forEach { executor.execute(runnable(it)) }
    }

    private fun newThread(threadName: String): ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { r ->
            Thread(r, threadName).apply { isDaemon = true }
        }
}
