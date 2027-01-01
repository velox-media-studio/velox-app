package io.github.veloxmediastudio.velox.core

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import io.github.veloxmediastudio.velox.data.model.FirstRunRules
import org.json.JSONObject
import uniffi.velox_ffi.FfiLocalRoot
import uniffi.velox_ffi.FfiLocalRootException
import uniffi.velox_ffi.FfiLocalRoots
import java.io.File
import java.security.SecureRandom
import java.util.UUID
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/** Pure mapping store for opaque local folder addresses (bookmark/SAF -> filesystem path). */
class LocalRootRegistry(
    private val appDocumentsDir: File,
    private val storageFile: File,
) : FfiLocalRoots {
    private val lock = ReentrantLock()
    private val random = SecureRandom()
    private val active = linkedMapOf<String, Entry>()
    private val removed = linkedMapOf<String, Entry>()
    private val tokens = linkedMapOf<String, String>()

    data class Entry(
        val address: String,
        val path: String,
        val uriString: String? = null,
        val displayName: String = "",
    )

    init {
        loadFromDisk()
    }

    fun appFolder(): File {
        if (!appDocumentsDir.exists()) appDocumentsDir.mkdirs()
        return appDocumentsDir
    }

    fun appFolderHasContent(): Boolean {
        val dir = appFolder()
        val children = dir.listFiles() ?: return false
        return children.any { !it.name.startsWith(".") }
    }

    /** Registers a local directory path (or returns existing address if already tracked or previously removed). */
    fun add(path: String, uriString: String? = null, displayName: String? = null): Entry = lock.withLock {
        val canonical = runCatching { File(path).canonicalPath }.getOrDefault(path)
        active.values.firstOrNull { it.path == canonical }?.let { return it }
        val prior = removed.values.firstOrNull { it.path == canonical }
        val address = prior?.address ?: "bookmark:${java.lang.Long.toUnsignedString(random.nextLong())}"
        if (prior != null) removed.remove(prior.address)
        val name = displayName?.takeIf { it.isNotBlank() } ?: File(canonical).name.ifBlank { canonical }
        val entry = Entry(address = address, path = canonical, uriString = uriString, displayName = name)
        active[address] = entry
        saveToDisk()
        entry
    }

    /** Replaces the backing folder for an existing opaque address (used when relocating a missing local folder). */
    fun replace(address: String, path: String, uriString: String? = null, displayName: String? = null): Entry = lock.withLock {
        val canonical = runCatching { File(path).canonicalPath }.getOrDefault(path)
        val name = displayName?.takeIf { it.isNotBlank() } ?: File(canonical).name.ifBlank { canonical }
        val entry = Entry(address = address, path = canonical, uriString = uriString, displayName = name)
        active[address] = entry
        removed.remove(address)
        saveToDisk()
        entry
    }

    fun remove(address: String) {
        lock.withLock {
            val entry = active.remove(address) ?: return
            removed[address] = entry
            while (removed.size > MAX_REMOVED) {
                val firstKey = removed.keys.firstOrNull() ?: break
                removed.remove(firstKey)
            }
            saveToDisk()
        }
    }

    fun entry(address: String): Entry? = lock.withLock { active[address] }

    override fun resolve(address: String): FfiLocalRoot {
        val targetPath = if (address == FirstRunRules.APP_FOLDER_ADDRESS) {
            appFolder().absolutePath
        } else {
            lock.withLock { active[address]?.path }
                ?: if (address.startsWith("/")) address else throw FfiLocalRootException.NotFound()
        }
        val dir = File(targetPath)
        if (!dir.exists()) throw FfiLocalRootException.NotFound()
        if (!dir.isDirectory || !dir.canRead()) throw FfiLocalRootException.PermissionDenied()
        val token = UUID.randomUUID().toString()
        lock.withLock { tokens[token] = targetPath }
        return FfiLocalRoot(token = token, path = dir.absolutePath)
    }

    override fun release(token: String) {
        lock.withLock { tokens.remove(token) }
    }

    private fun loadFromDisk() {
        if (!storageFile.isFile) return
        runCatching {
            val root = JSONObject(storageFile.readText(Charsets.UTF_8))
            readEntries(root.optJSONObject("active"), active)
            readEntries(root.optJSONObject("removed"), removed)
        }
    }

    private fun readEntries(obj: JSONObject?, out: MutableMap<String, Entry>) {
        if (obj == null) return
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val item = obj.optJSONObject(key) ?: continue
            val path = item.optString("path", "")
            if (path.isNotEmpty()) {
                out[key] = Entry(
                    address = key,
                    path = path,
                    uriString = item.optString("uri").takeIf { it.isNotEmpty() },
                    displayName = item.optString("name", ""),
                )
            }
        }
    }

    private fun saveToDisk() {
        runCatching {
            storageFile.parentFile?.mkdirs()
            val root = JSONObject()
            root.put("active", writeEntries(active))
            root.put("removed", writeEntries(removed))
            val tmp = File(storageFile.parentFile, "${storageFile.name}.tmp")
            tmp.writeText(root.toString(2), Charsets.UTF_8)
            tmp.renameTo(storageFile)
        }
    }

    private fun writeEntries(map: Map<String, Entry>): JSONObject {
        val obj = JSONObject()
        for ((k, v) in map) {
            obj.put(
                k,
                JSONObject().apply {
                    put("path", v.path)
                    if (v.uriString != null) put("uri", v.uriString)
                    put("name", v.displayName)
                },
            )
        }
        return obj
    }

    companion object {
        private const val MAX_REMOVED = 100
    }
}

/** Android SAF helpers for taking persistable tree permissions and resolving standard local storage tree URIs. */
object AndroidSafHelper {
    fun takePersistableReadPermission(context: Context, treeUri: Uri) {
        runCatching {
            context.contentResolver.takePersistableUriPermission(
                treeUri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        }
    }

    /**
     * Resolves a SAF tree URI from `com.android.externalstorage.documents` to its
     * filesystem path (primary external storage or mounted SD/USB volume).
     */
    fun resolveTreeUriToPath(treeUri: Uri): String? {
        if (treeUri.scheme == "file") return treeUri.path
        if (treeUri.authority != "com.android.externalstorage.documents") return null
        val docId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull() ?: return null
        val parts = docId.split(":", limit = 2)
        val volume = parts.getOrNull(0) ?: return null
        val rel = parts.getOrNull(1).orEmpty().trimStart('/')
        val base = if (volume.equals("primary", ignoreCase = true)) {
            Environment.getExternalStorageDirectory().absolutePath
        } else {
            "/storage/$volume"
        }
        return if (rel.isEmpty()) base else "$base/$rel"
    }

    fun displayNameForTreeUri(treeUri: Uri): String {
        val docId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull()
        val tail = docId?.substringAfter(':', docId)?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
        return tail ?: treeUri.lastPathSegment?.substringAfterLast('/') ?: "Folder"
    }
}
