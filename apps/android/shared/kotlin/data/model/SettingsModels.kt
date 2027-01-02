package io.github.veloxmediastudio.velox.data.model

interface ImageCacheClient {
    suspend fun size(): Long
    suspend fun clear()
}

object EmptyImageCacheClient : ImageCacheClient {
    override suspend fun size(): Long = 0L
    override suspend fun clear() {}
}

interface PreviewCacheClient {
    suspend fun size(): Long
    suspend fun clear()
}

object EmptyPreviewCacheClient : PreviewCacheClient {
    override suspend fun size(): Long = 0L
    override suspend fun clear() {}
}

/** What the app keeps on the device, by kind, for the storage page. */
enum class StorageKind { App, Database, Images, FolderListings, Previews, Subtitles, Documents, Other }

data class StorageItem(val kind: StorageKind, val bytes: Long, val files: Long)

data class DatabaseTable(val name: String, val bytes: Long)

data class DatabaseUsage(
    val fileBytes: Long,
    /** The write-ahead log. */
    val walBytes: Long,
    /** The shared-memory index and a rollback journal. */
    val otherBytes: Long,
    /** Empty pages inside the main file, reused before it grows. */
    val freeBytes: Long,
    /** Largest first. Empty when the contents could not be read. */
    val tables: List<DatabaseTable>,
    val unreadable: Boolean,
) {
    val totalBytes: Long get() = fileBytes + walBytes + otherBytes
}

data class StorageUsage(
    /** Fixed order, Other last. */
    val items: List<StorageItem>,
    val totalBytes: Long,
    val database: DatabaseUsage,
)

interface StorageClient {
    /** Walks every folder the app owns; takes a moment. */
    suspend fun usage(): StorageUsage
}

object EmptyStorageClient : StorageClient {
    override suspend fun usage(): StorageUsage = StorageUsage(
        items = emptyList(),
        totalBytes = 0L,
        database = DatabaseUsage(0L, 0L, 0L, 0L, emptyList(), unreadable = false),
    )
}

object StorageRules {
    /** How many tables are listed by name; the rest are one line. */
    const val LISTED_TABLES = 8

    /** Kinds worth a line: anything that holds files, the database, and the caches this page empties. */
    fun shown(usage: StorageUsage): List<StorageItem> =
        usage.items.filter { it.bytes > 0 || it.kind == StorageKind.Database || clearable(it.kind) }

    /** The kinds this page can empty. */
    fun clearable(kind: StorageKind): Boolean = kind == StorageKind.Images || kind == StorageKind.Previews

    /** The named tables and, when there are more, how many and how large the rest are. */
    fun tables(database: DatabaseUsage): Pair<List<DatabaseTable>, Pair<Int, Long>?> {
        val named = database.tables.take(LISTED_TABLES)
        val rest = database.tables.drop(LISTED_TABLES)
        return named to rest.takeIf { it.isNotEmpty() }?.let { it.size to it.sumOf(DatabaseTable::bytes) }
    }
}

enum class AppearanceChoice(val storedValue: String) {
    System("system"),
    Light("light"),
    Dark("dark"),
    ;

    companion object {
        fun fromStored(value: String?): AppearanceChoice =
            entries.firstOrNull { it.storedValue == value } ?: System
    }
}

sealed interface SourceProblem {
    data object Offline : SourceProblem
    data object WrongPassword : SourceProblem
    data class CertificateUntrusted(val certificate: Certificate) : SourceProblem
    data class CertificateChanged(val certificate: Certificate) : SourceProblem
    data object Keychain : SourceProblem
    data object FolderGone : SourceProblem

    companion object {
        fun from(source: SourceItem): SourceProblem? = when (val s = source.state) {
            SourceState.Unknown, SourceState.Connecting, SourceState.Online -> null
            SourceState.Offline -> Offline
            SourceState.WrongPassword -> WrongPassword
            is SourceState.CertificateUntrusted -> CertificateUntrusted(s.certificate)
            is SourceState.CertificateChanged -> CertificateChanged(s.presented)
            SourceState.KeychainUnavailable -> Keychain
            SourceState.NotFound -> if (source.kind == SourceKind.Local) FolderGone else Offline
        }
    }
}

object LibraryRules {
    fun included(rules: List<LibraryFolderRule>): List<LibraryFolderRule> = rules.filter { it.included }

    fun merged(old: List<LibraryFolderRule>, picked: List<FolderSelection>): List<LibraryFolderRule> {
        val result = picked.map { LibraryFolderRule(path = it.path, included = true, kind = it.kind) }.toMutableList()
        for (rule in old) {
            if (!rule.included &&
                picked.none { it.path == rule.path } &&
                picked.any { FolderPicks.isParent(it.path, rule.path) }
            ) {
                result.add(rule)
            }
        }
        return result.sortedBy { it.path }
    }

    fun removed(old: List<LibraryFolderRule>, picked: Set<String>): List<String> =
        included(old).map { it.path }.filter { path ->
            path !in picked && picked.none { FolderPicks.isParent(it, path) }
        }
}

object FirstRunRules {
    const val APP_FOLDER_ADDRESS = "app-documents"

    /**
     * Show the first-run screen when there are no sources at all, or only the
     * auto-created app local folder and it has no media yet.
     */
    fun wanted(sources: List<SourceItem>, appFolderHasContent: Boolean): Boolean {
        if (sources.isEmpty()) return true
        val onlyAppFolder = sources.size == 1 &&
            sources[0].kind == SourceKind.Local &&
            sources[0].displayAddress == APP_FOLDER_ADDRESS
        return onlyAppFolder && !appFolderHasContent
    }
}
