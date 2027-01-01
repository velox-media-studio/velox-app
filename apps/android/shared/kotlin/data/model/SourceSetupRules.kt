package io.github.veloxmediastudio.velox.data.model

import kotlinx.coroutines.CancellationException

/** Pure rules for adding/editing a source, folder selection coverage, nearby servers, and playback problems. */
object SourceSetupRules {
    val networkKinds: List<SourceKind> = listOf(SourceKind.Smb, SourceKind.Webdav)

    fun trimmed(text: String): String = text.trim()

    fun isUnencrypted(kind: SourceKind, address: String): Boolean =
        kind == SourceKind.Webdav && trimmed(address).lowercase().startsWith("http://")

    /** Splits "domain\\name" for SMB. Anything else stays a username. */
    fun login(kind: SourceKind, username: String): Pair<String?, String?> {
        val name = trimmed(username)
        if (name.isEmpty()) return null to null
        if (kind != SourceKind.Smb) return null to name
        val slash = name.indexOf('\\')
        if (slash < 0) return null to name
        val domain = name.substring(0, slash)
        val user = name.substring(slash + 1)
        if (user.isEmpty()) return null to name
        return (domain.ifEmpty { null }) to user
    }

    fun draft(
        kind: SourceKind,
        address: String,
        username: String,
        password: String,
        trustedCertificate: String? = null,
    ): SourceDraft {
        val (domain, user) = login(kind, username)
        return SourceDraft(
            kind = kind,
            address = trimmed(address),
            username = user,
            password = password.ifEmpty { null },
            domain = domain,
            trustedCertificate = trustedCertificate,
        )
    }

    fun host(address: String): String {
        var rest = trimmed(address)
        val scheme = rest.indexOf("://")
        if (scheme >= 0) rest = rest.substring(scheme + 3)
        while (rest.startsWith("/") || rest.startsWith("\\")) rest = rest.drop(1)
        val pathIdx = rest.indexOfFirst { it == '/' || it == '\\' }
        if (pathIdx >= 0) rest = rest.substring(0, pathIdx)
        val at = rest.lastIndexOf('@')
        if (at >= 0) rest = rest.substring(at + 1)
        if (rest.startsWith("[")) {
            val close = rest.indexOf(']')
            if (close > 0) return rest.substring(1, close)
        }
        if (rest.count { it == ':' } == 1) {
            rest = rest.substringBefore(':')
        }
        return rest
    }

    /** "AB12 CD34 …": 4-hex-char groups easy to compare visually. */
    fun groupedFingerprint(fingerprint: String): String {
        val hex = fingerprint.uppercase().filter { it in '0'..'9' || it in 'A'..'F' }
        return hex.chunked(4).joinToString(" ")
    }
}

/** Picked folders for the library; a picked parent always covers all of its descendants. */
data class FolderPicks(val paths: Set<String> = emptySet()) {
    fun covering(path: String): String? = paths.firstOrNull { isParent(it, path) }
    fun contains(path: String): Boolean = path in paths
    fun includes(path: String): Boolean = contains(path) || covering(path) != null

    fun set(path: String, picked: Boolean): FolderPicks {
        if (covering(path) != null) return this
        val next = if (picked) {
            paths.filterNot { isParent(path, it) }.toSet() + path
        } else {
            paths - path
        }
        return FolderPicks(next)
    }

    companion object {
        fun isParent(parent: String, path: String): Boolean {
            if (parent == path) return false
            return parent.isEmpty() || path.startsWith("$parent/")
        }
    }
}

enum class SetupField { Address, Username, Password, General }

sealed interface SetupProblem {
    data class Unreachable(val address: String) : SetupProblem
    data object NoLocalNetwork : SetupProblem
    data object WrongPassword : SetupProblem
    data class NotAServer(val kind: SourceKind) : SetupProblem
    data class InvalidAddress(val kind: SourceKind) : SetupProblem
    data object PermissionDenied : SetupProblem
    data object FolderNotFound : SetupProblem
    data object ShareListingDenied : SetupProblem
    data class AlreadyAdded(val sourceId: Long) : SetupProblem
    data object Keychain : SetupProblem
    data object Storage : SetupProblem
    data object ConnectFailed : SetupProblem
    data object SaveFailed : SetupProblem

    val field: SetupField
        get() = when (this) {
            is Unreachable, is NotAServer, is InvalidAddress, FolderNotFound, ShareListingDenied, is AlreadyAdded ->
                SetupField.Address
            WrongPassword -> SetupField.Password
            PermissionDenied, NoLocalNetwork, Keychain, Storage, ConnectFailed, SaveFailed ->
                SetupField.General
        }

    companion object {
        fun connecting(error: Throwable, draft: SourceDraft): SetupProblem? {
            if (error is CancellationException) return null
            return when (error) {
                is SourceError.Cancelled -> null
                is SourceError.Offline, is SourceError.TemporarilyUnavailable -> Unreachable(draft.address)
                is SourceError.WrongPassword -> WrongPassword
                is SourceError.NotAServer -> NotAServer(draft.kind)
                is SourceError.InvalidAddress -> InvalidAddress(draft.kind)
                is SourceError.PermissionDenied -> PermissionDenied
                is SourceError.NotFound -> FolderNotFound
                is SourceError.ShareListingDenied -> ShareListingDenied
                is SourceError.AlreadyExists -> AlreadyAdded(error.sourceId)
                is SourceError.KeychainLocked, is SourceError.KeychainUnavailable -> Keychain
                else -> ConnectFailed
            }
        }

        fun saving(error: Throwable): SetupProblem? {
            if (error is CancellationException) return null
            return when (error) {
                is SourceError.Cancelled -> null
                is SourceError.KeychainLocked, is SourceError.KeychainUnavailable -> Keychain
                is SourceError.Storage -> Storage
                is SourceError.AlreadyExists -> AlreadyAdded(error.sourceId)
                else -> SaveFailed
            }
        }
    }
}

data class NearbyServer(
    val id: String,
    val name: String,
    val kind: SourceKind,
    val host: String?,
    val port: Int?,
    val path: String = "",
    val secure: Boolean = false,
    val alreadyAddedSourceId: Long? = null,
) {
    val address: String?
        get() {
            val h = host?.takeIf { it.isNotBlank() } ?: return null
            return when (kind) {
                SourceKind.Smb -> if (port != null && port != 445) "smb://$h:$port" else "smb://$h"
                SourceKind.Webdav -> {
                    val scheme = if (secure) "https" else "http"
                    val defaultPort = if (secure) 443 else 80
                    val portPart = if (port != null && port != defaultPort) ":$port" else ""
                    val cleanPath = path.trimStart('/')
                    if (cleanPath.isEmpty()) "$scheme://$h$portPart" else "$scheme://$h$portPart/$cleanPath"
                }
                else -> h
            }
        }
}

object NearbyDiscoveryRules {
    /** Deduplicates discovered LAN services by host+kind, preferring HTTPS WebDAV over HTTP. */
    fun merge(discovered: List<NearbyServer>, savedSources: List<SourceItem>): List<NearbyServer> {
        val savedByHostKind = savedSources
            .filter { it.kind == SourceKind.Smb || it.kind == SourceKind.Webdav }
            .associateBy { SourceSetupRules.host(it.displayAddress).lowercase() to it.kind }

        val best = linkedMapOf<Pair<String, SourceKind>, NearbyServer>()
        for (item in discovered) {
            val hostKey = (item.host ?: item.name).lowercase()
            val key = hostKey to item.kind
            val existing = best[key]
            val candidate = if (existing == null) {
                item
            } else if (item.kind == SourceKind.Webdav && item.secure && !existing.secure) {
                item
            } else if (existing.host == null && item.host != null) {
                item
            } else {
                existing
            }
            val savedId = savedByHostKind[key]?.id
            best[key] = candidate.copy(alreadyAddedSourceId = savedId)
        }
        return best.values.sortedWith(compareBy<NearbyServer> { it.name.lowercase() }.thenBy { it.kind.ordinal })
    }
}

/** Why playing a source file failed and whether retry makes sense. */
enum class PlaybackProblem(val canRetry: Boolean) {
    Offline(true),
    WrongPassword(true),
    PermissionDenied(true),
    Gone(false),
    Certificate(true),
    Keychain(true),
    Other(true),
    ;

    companion object {
        fun from(error: SourceError): PlaybackProblem? = when (error) {
            is SourceError.Cancelled -> null
            is SourceError.Offline, is SourceError.TemporarilyUnavailable -> Offline
            is SourceError.WrongPassword -> WrongPassword
            is SourceError.PermissionDenied -> PermissionDenied
            is SourceError.NotFound, is SourceError.SourceRemoved -> Gone
            is SourceError.CertificateChanged, is SourceError.CertificateUntrusted -> Certificate
            is SourceError.KeychainLocked, is SourceError.KeychainUnavailable -> Keychain
            else -> Other
        }
    }
}
