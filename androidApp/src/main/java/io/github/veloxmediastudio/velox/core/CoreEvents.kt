package io.github.veloxmediastudio.velox.core

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import uniffi.velox_ffi.FfiCoreListener
import uniffi.velox_ffi.FfiScanPhase
import uniffi.velox_ffi.FfiScanState
import uniffi.velox_ffi.FfiSourceStatus
import java.util.UUID
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

fun FfiScanPhase.isFinal(): Boolean = when (this) {
    is FfiScanPhase.Completed, is FfiScanPhase.Failed, is FfiScanPhase.Cancelled -> true
    is FfiScanPhase.Queued, is FfiScanPhase.Listing, is FfiScanPhase.Identifying -> false
}

/**
 * Turns Rust core callbacks into coalescing per-subscriber Flows.
 *
 * Callbacks never block on the main thread or slow subscribers: unread library
 * revisions merge to max, source statuses deduplicate by sourceId, and
 * non-final scan states deduplicate per source while final scan states are
 * never dropped.
 */
class CoreEvents : FfiCoreListener {
    private val library = CoalescingTopic<ULong> { pending, revision ->
        val next = maxOf(pending.firstOrNull() ?: 0uL, revision)
        pending.clear()
        pending.add(next)
    }

    private val sources = CoalescingTopic<FfiSourceStatus> { pending, status ->
        pending.removeAll { it.sourceId == status.sourceId }
        pending.add(status)
    }

    private val scans = CoalescingTopic<FfiScanState> { pending, state ->
        val idx = pending.indexOfLast { it.sourceId == state.sourceId }
        if (idx >= 0 && !pending[idx].phase.isFinal()) {
            pending.removeAt(idx)
        }
        pending.add(state)
    }

    fun libraryChanges(): Flow<ULong> = library.subscribe()
    fun sourceChanges(): Flow<FfiSourceStatus> = sources.subscribe()
    fun scanChanges(): Flow<FfiScanState> = scans.subscribe()

    fun finish() {
        library.finish()
        sources.finish()
        scans.finish()
    }

    val subscriberCount: Int
        get() = library.count + sources.count + scans.count

    override fun onLibraryChanged(revision: ULong) {
        library.publish(revision)
    }

    override fun onSourceChanged(status: FfiSourceStatus) {
        sources.publish(status)
    }

    override fun onScanChanged(state: FfiScanState) {
        scans.publish(state)
    }
}

private class CoalescingTopic<T>(
    private val merge: (MutableList<T>, T) -> Unit,
) {
    private val lock = ReentrantLock()
    private val subscribers = linkedMapOf<UUID, Mailbox<T>>()
    private var finished = false

    val count: Int
        get() = lock.withLock { subscribers.size }

    fun subscribe(): Flow<T> = flow {
        val id = UUID.randomUUID()
        val mailbox = Mailbox(merge)
        val alreadyFinished = lock.withLock {
            if (!finished) {
                subscribers[id] = mailbox
            }
            finished
        }
        if (alreadyFinished) {
            mailbox.finish(discarding = false)
            return@flow
        }
        try {
            while (true) {
                val next = mailbox.take() ?: break
                emit(next)
            }
        } finally {
            mailbox.finish(discarding = true)
            lock.withLock { subscribers.remove(id) }
        }
    }

    fun publish(value: T) {
        val targets = lock.withLock { subscribers.values.toList() }
        for (mailbox in targets) {
            mailbox.push(value)
        }
    }

    fun finish() {
        val targets = lock.withLock {
            finished = true
            val copy = subscribers.values.toList()
            subscribers.clear()
            copy
        }
        for (mailbox in targets) {
            mailbox.finish(discarding = false)
        }
    }
}

private class Mailbox<T>(
    private val merge: (MutableList<T>, T) -> Unit,
) {
    private val lock = ReentrantLock()
    private val pending = ArrayDeque<T>()
    private val signal = Channel<Unit>(Channel.CONFLATED)
    private var finished = false

    fun push(value: T) {
        lock.withLock {
            if (finished) return
            val list = pending.toMutableList()
            merge(list, value)
            pending.clear()
            pending.addAll(list)
        }
        signal.trySend(Unit)
    }

    suspend fun take(): T? {
        while (true) {
            val item = lock.withLock {
                if (pending.isNotEmpty()) {
                    pending.removeFirst() to false
                } else if (finished) {
                    null to true
                } else {
                    null to false
                }
            }
            if (item.first != null) return item.first
            if (item.second) return null
            val received = signal.receiveCatching()
            if (received.isClosed) {
                return lock.withLock { if (pending.isNotEmpty()) pending.removeFirst() else null }
            }
        }
    }

    fun finish(discarding: Boolean) {
        lock.withLock {
            finished = true
            if (discarding) pending.clear()
        }
        signal.close()
    }
}
