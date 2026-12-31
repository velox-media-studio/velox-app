package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.core.ArtworkPipeline
import io.github.veloxmediastudio.velox.core.CoreEvents
import io.github.veloxmediastudio.velox.core.MemorySecretStore
import io.github.veloxmediastudio.velox.core.NetworkChangeFilter
import io.github.veloxmediastudio.velox.core.NetworkSignature
import io.github.veloxmediastudio.velox.data.model.ImageRef
import io.github.veloxmediastudio.velox.data.model.SourceError
import io.github.veloxmediastudio.velox.live.CoreErrors
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.velox_ffi.FfiLibraryException
import uniffi.velox_ffi.FfiLocalRootException
import uniffi.velox_ffi.FfiMetadataStatus
import uniffi.velox_ffi.FfiScanPhase
import uniffi.velox_ffi.FfiScanState
import uniffi.velox_ffi.FfiSourceException
import uniffi.velox_ffi.FfiSourceState
import uniffi.velox_ffi.FfiSourceStatus

class CoreAdaptersTest {
    @Test fun coreEventsCoalesceRevisionsAndPreserveFinalScanPhases() = runTest {
        val events = CoreEvents()
        val revisions = mutableListOf<ULong>()
        val scans = mutableListOf<FfiScanState>()
        val statuses = mutableListOf<FfiSourceStatus>()

        val j1 = launch { events.libraryChanges().toList(revisions) }
        val j2 = launch { events.scanChanges().toList(scans) }
        val j3 = launch { events.sourceChanges().toList(statuses) }
        advanceUntilIdle()
        assertEquals(3, events.subscriberCount)

        events.onLibraryChanged(3uL)
        events.onLibraryChanged(7uL)
        events.onLibraryChanged(5uL)

        events.onSourceChanged(FfiSourceStatus(1uL, FfiSourceState.Connecting, null))
        events.onSourceChanged(FfiSourceStatus(1uL, FfiSourceState.Online, 100L))

        events.onScanChanged(FfiScanState(1uL, null, FfiScanPhase.Queued))
        events.onScanChanged(FfiScanState(1uL, null, FfiScanPhase.Listing))
        events.onScanChanged(FfiScanState(1uL, null, FfiScanPhase.Completed(5uL, 0uL, FfiMetadataStatus.OK)))

        events.finish()
        advanceUntilIdle()
        j1.join()
        j2.join()
        j3.join()

        assertEquals(listOf(7uL), revisions)
        assertEquals(1, statuses.size)
        assertEquals(FfiSourceState.Online, statuses.single().state)
        assertTrue(scans.last().phase is FfiScanPhase.Completed)
        assertEquals(0, events.subscriberCount)
    }

    @Test fun memorySecretStoreRoundTripsSecrets() {
        val store = MemorySecretStore()
        assertNull(store.load("ref-1"))
        store.save("ref-1", "s3cr3t")
        store.save("ref-2", "other")
        assertEquals("s3cr3t", store.load("ref-1"))
        assertEquals(listOf("ref-1", "ref-2"), store.list())
        store.delete("ref-1")
        assertNull(store.load("ref-1"))
        assertEquals(listOf("ref-2"), store.list())
    }

    @Test fun networkChangeFilterDetectsMeteredAndConnectivityTransitions() {
        val filter = NetworkChangeFilter()
        val wifi = NetworkSignature(reachable = true, transports = setOf(1), metered = false)
        val first = filter.observe(wifi)
        assertTrue(first.meteredChanged)
        assertFalse(first.connectivityChanged)

        val same = filter.observe(wifi)
        assertFalse(same.meteredChanged)
        assertFalse(same.connectivityChanged)

        val cell = NetworkSignature(reachable = true, transports = setOf(0), metered = true)
        val switched = filter.observe(cell)
        assertTrue(switched.meteredChanged)
        assertTrue(switched.connectivityChanged)
    }

    @Test fun coreErrorsMapsEveryExceptionCategory() {
        assertEquals(SourceError.Offline, CoreErrors.from(FfiSourceException.Offline()))
        assertEquals(SourceError.WrongPassword, CoreErrors.from(FfiSourceException.WrongPassword()))
        assertEquals(SourceError.NotFound, CoreErrors.from(FfiLibraryException.NotFound()))
        assertEquals(SourceError.Cancelled, CoreErrors.from(FfiLibraryException.Superseded()))
        assertEquals(SourceError.NotFound, CoreErrors.from(FfiLocalRootException.NotFound()))
        assertTrue(CoreErrors.from(FfiLocalRootException.PermissionDenied()) is SourceError.PermissionDenied)
    }

    @Test fun artworkHelpersAndImageRefRoundTrip() {
        assertEquals(180, ArtworkPipeline.quantizeWidth(120))
        assertEquals(360, ArtworkPipeline.quantizeWidth(300))
        assertEquals(1920, ArtworkPipeline.quantizeWidth(4000))
        assertEquals(1, ArtworkPipeline.computeInSampleSize(360, 360))
        assertEquals(4, ArtworkPipeline.computeInSampleSize(1600, 360))

        val core = ImageRef.Core(42L)
        assertEquals(core, ImageRef.fromKey(core.toKey()))
        val file = ImageRef.LocalFile("/tmp/poster.jpg")
        assertEquals(file, ImageRef.fromKey(file.toKey()))
        val asset = ImageRef.Asset("art_lantern")
        assertEquals(asset, ImageRef.fromKey(asset.toKey()))
    }

    @Test fun stringResourcesHaveEnAndZhParity() {
        fun keysOf(path: String): Set<String> {
            val doc = javax.xml.parsers.DocumentBuilderFactory.newInstance().newDocumentBuilder()
                .parse(java.io.File(path))
            val nodes = doc.getElementsByTagName("string")
            return buildSet {
                for (i in 0 until nodes.length) {
                    val el = nodes.item(i) as org.w3c.dom.Element
                    add(el.getAttribute("name"))
                }
            }
        }
        val en = keysOf("src/main/res/values/strings.xml")
        val zh = keysOf("src/main/res/values-zh-rCN/strings.xml")
        assertEquals(en, zh)
    }
}
