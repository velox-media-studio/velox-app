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
