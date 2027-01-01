package io.github.veloxmediastudio.velox.core

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import io.github.veloxmediastudio.velox.data.model.ImageRef
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import uniffi.velox_ffi.FfiImageException
import java.io.File
import java.util.concurrent.ConcurrentHashMap

data class ArtworkLoadedFile(
    val path: String,
    val width: Int,
    val height: Int,
)

enum class ArtworkFailure { NotAvailable, Unreachable, Broken, Storage }

class ArtworkLoadException(val reason: ArtworkFailure) : Exception(reason.name)

interface ArtworkSource {
    suspend fun load(imageId: Long, minWidthPx: Int): ArtworkLoadedFile
}

class CoreArtworkSource(private val host: CoreHost) : ArtworkSource {
    override suspend fun load(imageId: Long, minWidthPx: Int): ArtworkLoadedFile {
        val services = host.services() ?: throw ArtworkLoadException(ArtworkFailure.Storage)
        val req = services.core.imageRequest(imageId.toULong(), minWidthPx.coerceAtLeast(1).toUInt())
        try {
            val loaded = req.load()
            return ArtworkLoadedFile(
                path = loaded.path,
                width = loaded.width.toInt(),
                height = loaded.height.toInt(),
            )
        } catch (e: CancellationException) {
            runCatching { req.cancel() }
            throw e
        } catch (e: FfiImageException.NotAvailable) {
            throw ArtworkLoadException(ArtworkFailure.NotAvailable)
        } catch (e: FfiImageException.Broken) {
            throw ArtworkLoadException(ArtworkFailure.Broken)
        } catch (e: FfiImageException.Unreachable) {
            throw ArtworkLoadException(ArtworkFailure.Unreachable)
        } catch (e: FfiImageException.Cancelled) {
            throw CancellationException("image request cancelled")
        } catch (_: Throwable) {
            throw ArtworkLoadException(ArtworkFailure.Storage)
        }
    }
}

/**
 * Bounded, quantized, LRU-cached image loader for Rust core artwork and local files.
 *
 * Mirrors iOS `ArtworkPipeline`: quantizes requested widths, caps concurrent
 * off-main-thread decodes to 3, remembers permanent refusals for 10 minutes,
 * and retries transient failures on network restore.
 */
class ArtworkPipeline(
    maxMemoryBytes: Int = defaultCacheBytes(),
) {
    @Volatile
    var source: ArtworkSource? = null

    private val decodeSemaphore = Semaphore(permits = 3)
    private val permanentFailures = ConcurrentHashMap<Long, Long>()
    private val transientFailures = ConcurrentHashMap<Long, Long>()
    private val inFlight = ConcurrentHashMap<String, kotlinx.coroutines.CompletableDeferred<Bitmap?>>()

    private val _retrySignal = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val retrySignal: SharedFlow<Unit> = _retrySignal.asSharedFlow()

    private val memoryCache = object : LruCache<String, Bitmap>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }

    fun cached(ref: ImageRef, minWidthPx: Int): Bitmap? {
        val bucket = quantizeWidth(minWidthPx)
        val exact = memoryCache.get(cacheKey(ref, bucket))
        if (exact != null) return exact
        // Serve any larger cached width immediately if available.
        if (ref is ImageRef.Core) {
            for (w in WIDTH_BUCKETS) {
                if (w >= bucket) {
                    memoryCache.get(cacheKey(ref, w))?.let { return it }
                }
            }
        }
        return null
    }

    suspend fun load(ref: ImageRef, minWidthPx: Int): Bitmap? {
        val bucket = quantizeWidth(minWidthPx)
        cached(ref, bucket)?.let { return it }
        if (ref is ImageRef.Asset) return null

        val key = cacheKey(ref, bucket)
        val mine = kotlinx.coroutines.CompletableDeferred<Bitmap?>()
        val existing = inFlight.putIfAbsent(key, mine)
        if (existing != null) {
            return existing.await()
        }
        return try {
            val result = when (ref) {
                is ImageRef.Asset -> null
                is ImageRef.LocalFile -> decodeFile(ref.path, bucket)?.also {
                    memoryCache.put(key, it)
                }
                is ImageRef.Core -> loadCore(ref, bucket)
            }
            mine.complete(result)
            result
        } catch (t: Throwable) {
            mine.complete(null)
            throw t
        } finally {
            inFlight.remove(key, mine)
        }
    }

    private suspend fun loadCore(ref: ImageRef.Core, bucket: Int): Bitmap? {
        val now = System.currentTimeMillis()
        permanentFailures[ref.imageId]?.let { until ->
            if (now < until) return null
            permanentFailures.remove(ref.imageId)
        }
        transientFailures[ref.imageId]?.let { until ->
            if (now < until) return null
            transientFailures.remove(ref.imageId)
        }
        val src = source ?: return null
        val file = try {
            src.load(ref.imageId, bucket)
        } catch (e: CancellationException) {
            throw e
        } catch (e: ArtworkLoadException) {
            when (e.reason) {
                ArtworkFailure.NotAvailable, ArtworkFailure.Broken ->
                    permanentFailures[ref.imageId] = now + PERMANENT_REFUSAL_MS
                ArtworkFailure.Unreachable, ArtworkFailure.Storage ->
                    transientFailures[ref.imageId] = now + TRANSIENT_RETRY_MS
            }
            return null
        } catch (_: Throwable) {
            transientFailures[ref.imageId] = now + TRANSIENT_RETRY_MS
            return null
        }

        return decodeFile(file.path, bucket)?.also {
            memoryCache.put(cacheKey(ref, bucket), it)
        }
    }

    private suspend fun decodeFile(path: String, targetWidthPx: Int): Bitmap? =
        decodeSemaphore.withPermit {
            withContext(Dispatchers.IO) {
                val f = File(path)
                if (!f.isFile) return@withContext null
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeFile(path, bounds)
                if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@withContext null
                val sampleSize = computeInSampleSize(bounds.outWidth, targetWidthPx)
                val isOpaqueJpeg = bounds.outMimeType.equals("image/jpeg", ignoreCase = true)
                val opts = BitmapFactory.Options().apply {
                    inSampleSize = sampleSize
                    inPreferredConfig = if (isOpaqueJpeg) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888
                }
                BitmapFactory.decodeFile(path, opts)
            }
        }

    fun retryFailed() {
        transientFailures.clear()
        _retrySignal.tryEmit(Unit)
    }

    fun trimMemory(aggressive: Boolean) {
        if (aggressive) {
            memoryCache.evictAll()
        } else {
            memoryCache.trimToSize(memoryCache.maxSize() / 4)
        }
    }

    fun clearAll() {
        memoryCache.evictAll()
        permanentFailures.clear()
        transientFailures.clear()
    }

    private fun cacheKey(ref: ImageRef, bucket: Int): String = "${ref.toKey()}@$bucket"

    companion object {
        val WIDTH_BUCKETS = intArrayOf(180, 360, 720, 1280, 1920)
        private const val PERMANENT_REFUSAL_MS = 10 * 60_000L
        private const val TRANSIENT_RETRY_MS = 30_000L

        fun defaultCacheBytes(): Int {
            val eighthHeap = Runtime.getRuntime().maxMemory() / 8L
            return eighthHeap.coerceIn(16L * 1024L * 1024L, 64L * 1024L * 1024L).toInt()
        }

        fun quantizeWidth(px: Int): Int {
            for (w in WIDTH_BUCKETS) {
                if (px <= w) return w
            }
            return WIDTH_BUCKETS.last()
        }

        fun computeInSampleSize(rawWidth: Int, targetWidth: Int): Int {
            var sample = 1
            if (targetWidth <= 0 || rawWidth <= targetWidth) return 1
            while (rawWidth / (sample * 2) >= targetWidth) {
                sample *= 2
            }
            return sample
        }
    }
}
