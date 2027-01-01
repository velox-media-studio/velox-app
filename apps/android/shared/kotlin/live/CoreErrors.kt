package io.github.veloxmediastudio.velox.live

import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.core.CoreHostState
import io.github.veloxmediastudio.velox.core.CoreOpenFailure
import io.github.veloxmediastudio.velox.core.CoreServices
import io.github.veloxmediastudio.velox.data.model.SourceError
import io.github.veloxmediastudio.velox.data.model.SourceState
import kotlinx.coroutines.CancellationException
import uniffi.velox_ffi.FfiLibraryException
import uniffi.velox_ffi.FfiLocalRootException
import uniffi.velox_ffi.FfiSourceException

/** Exhaustive UniFFI -> SourceError mapping mirroring apps/apple/Velox/Live/CoreErrors.swift. */
object CoreErrors {
    fun fromSourceException(e: FfiSourceException): SourceError = when (e) {
        is FfiSourceException.Offline -> SourceError.Offline
        is FfiSourceException.TemporarilyUnavailable -> SourceError.TemporarilyUnavailable
        is FfiSourceException.WrongPassword -> SourceError.WrongPassword
        is FfiSourceException.PermissionDenied -> SourceError.PermissionDenied(account = e.account)
        is FfiSourceException.NotFound -> SourceError.NotFound
        is FfiSourceException.CertificateUntrusted ->
            SourceError.CertificateUntrusted(certificate = e.certificate.toModel())
        is FfiSourceException.CertificateChanged ->
            SourceError.CertificateChanged(expected = e.expected, presented = e.presented.toModel())
        is FfiSourceException.ShareListingDenied -> SourceError.ShareListingDenied
        is FfiSourceException.NotAServer -> SourceError.NotAServer
        is FfiSourceException.Unsupported -> SourceError.Unsupported
        is FfiSourceException.KeychainLocked -> SourceError.KeychainLocked
        is FfiSourceException.KeychainUnavailable -> SourceError.KeychainUnavailable
        is FfiSourceException.InvalidAddress -> SourceError.InvalidAddress(problem = e.problem.toModel())
        is FfiSourceException.AlreadyExists -> SourceError.AlreadyExists(sourceId = e.sourceId.toLong())
        is FfiSourceException.SourceRemoved -> SourceError.SourceRemoved
        is FfiSourceException.Cancelled -> SourceError.Cancelled
        is FfiSourceException.Storage -> SourceError.Storage
        is FfiSourceException.Closed -> SourceError.Closed
        is FfiSourceException.Other -> SourceError.Other
    }

    fun fromLibraryException(e: FfiLibraryException): SourceError = when (e) {
        is FfiLibraryException.NotFound -> SourceError.NotFound
        is FfiLibraryException.InvalidArgument -> SourceError.Other
        is FfiLibraryException.Busy -> SourceError.TemporarilyUnavailable
        is FfiLibraryException.Storage -> SourceError.Storage
        is FfiLibraryException.Superseded -> SourceError.Cancelled
    }

    fun fromLocalRootException(e: FfiLocalRootException): SourceError = when (e) {
        is FfiLocalRootException.NotFound -> SourceError.NotFound
        is FfiLocalRootException.PermissionDenied -> SourceError.PermissionDenied(account = null)
        is FfiLocalRootException.Failed -> SourceError.Other
    }

    fun from(error: Throwable): SourceError = when (error) {
        is SourceError -> error
        is FfiSourceException -> fromSourceException(error)
        is FfiLibraryException -> fromLibraryException(error)
        is FfiLocalRootException -> fromLocalRootException(error)
        is CancellationException -> SourceError.Cancelled
        else -> SourceError.Other
    }

    fun fromState(state: SourceState): SourceError? = when (state) {
        SourceState.Unknown, SourceState.Connecting, SourceState.Online -> null
        SourceState.Offline -> SourceError.Offline
        SourceState.WrongPassword -> SourceError.WrongPassword
        is SourceState.CertificateUntrusted -> SourceError.CertificateUntrusted(state.certificate)
        is SourceState.CertificateChanged -> SourceError.CertificateChanged(state.expected, state.presented)
        SourceState.KeychainUnavailable -> SourceError.KeychainUnavailable
        SourceState.NotFound -> SourceError.NotFound
    }
}

suspend inline fun <T> coreCall(crossinline block: suspend () -> T): T = try {
    block()
} catch (e: CancellationException) {
    throw e
} catch (e: Throwable) {
    throw CoreErrors.from(e)
}

suspend fun CoreHost.openServices(): CoreServices {
    services()?.let { return it }
    val failed = state.value as? CoreHostState.Failed
    if (failed?.reason == CoreOpenFailure.Storage) throw SourceError.Storage
    throw SourceError.Closed
}
