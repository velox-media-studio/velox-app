package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.Certificate
import io.github.veloxmediastudio.velox.data.model.FirstRunRules
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.FolderPicks
import io.github.veloxmediastudio.velox.data.model.FolderRef
import io.github.veloxmediastudio.velox.data.model.FolderSelection
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryRules
import io.github.veloxmediastudio.velox.data.model.NearbyDiscoveryRules
import io.github.veloxmediastudio.velox.data.model.NearbyServer
import io.github.veloxmediastudio.velox.data.model.PlaybackProblem
import io.github.veloxmediastudio.velox.data.model.SetupField
import io.github.veloxmediastudio.velox.data.model.SetupProblem
import io.github.veloxmediastudio.velox.data.model.SourceDraft
import io.github.veloxmediastudio.velox.data.model.SourceError
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceProblem
import io.github.veloxmediastudio.velox.data.model.SourceSetupRules
import io.github.veloxmediastudio.velox.data.model.SourceState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SourceSetupAndModelsTest {
    @Test fun setupRulesParseDomainLoginHostAndFingerprint() {
        assertTrue(SourceSetupRules.isUnencrypted(SourceKind.Webdav, "  HTTP://nas.local/dav "))
        assertFalse(SourceSetupRules.isUnencrypted(SourceKind.Webdav, "https://nas.local/dav"))
        assertFalse(SourceSetupRules.isUnencrypted(SourceKind.Smb, "http://nas.local"))

        assertEquals("WORKGROUP" to "alice", SourceSetupRules.login(SourceKind.Smb, "WORKGROUP\\alice"))
        assertEquals(null to "alice", SourceSetupRules.login(SourceKind.Smb, "alice"))
        assertEquals(null to "WORKGROUP\\alice", SourceSetupRules.login(SourceKind.Webdav, "WORKGROUP\\alice"))

        assertEquals("nas.example", SourceSetupRules.host("https://user@nas.example:8443/dav"))
        assertEquals("2001:db8::1", SourceSetupRules.host("smb://[2001:db8::1]:445/share"))
        assertEquals("192.168.1.10", SourceSetupRules.host("192.168.1.10"))

        assertEquals("AB12 CD34 EF56", SourceSetupRules.groupedFingerprint("ab12:cd34-ef56"))
    }

    @Test fun folderPicksParentCoversChildren() {
        var picks = FolderPicks()
        picks = picks.set("Movies/4K", true)
        picks = picks.set("Movies/1080p", true)
        assertEquals(setOf("Movies/4K", "Movies/1080p"), picks.paths)

        // Picking parent drops child picks
        picks = picks.set("Movies", true)
        assertEquals(setOf("Movies"), picks.paths)
        assertTrue(picks.includes("Movies/4K"))
        assertEquals("Movies", picks.covering("Movies/4K"))

        // Toggling a covered child is a no-op
        picks = picks.set("Movies/4K", false)
        assertEquals(setOf("Movies"), picks.paths)
    }

    @Test fun nearbyDiscoveryDeduplicatesAndPrefersHttps() {
        val discovered = listOf(
            NearbyServer("1", "NAS", SourceKind.Webdav, "192.168.1.20", 5005, secure = false),
            NearbyServer("2", "NAS", SourceKind.Webdav, "192.168.1.20", 5006, secure = true),
            NearbyServer("3", "NAS", SourceKind.Smb, "192.168.1.20", 445),
        )
        val saved = listOf(
            SourceItem(9L, SourceKind.Smb, "My NAS", "smb://192.168.1.20/media", state = SourceState.Online),
        )
        val merged = NearbyDiscoveryRules.merge(discovered, saved)
        assertEquals(2, merged.size)
        val smb = merged.first { it.kind == SourceKind.Smb }
        val dav = merged.first { it.kind == SourceKind.Webdav }
        assertEquals(9L, smb.alreadyAddedSourceId)
        assertTrue(dav.secure)
        assertNull(dav.alreadyAddedSourceId)
        assertEquals("https://192.168.1.20:5006", dav.address)
    }

    @Test fun libraryRulesMergeExclusionsAndDetectRemoved() {
        val old = listOf(
            LibraryFolderRule("Movies", included = true, kind = FolderKind.Movie),
            LibraryFolderRule("Movies/Extras", included = false, kind = FolderKind.Auto),
            LibraryFolderRule("TV", included = true, kind = FolderKind.Show),
        )
        val picked = listOf(FolderSelection("Movies", FolderKind.Movie))
        val merged = LibraryRules.merged(old, picked)
        assertEquals(2, merged.size)
        assertTrue(merged.any { it.path == "Movies/Extras" && !it.included })
        assertEquals(listOf("TV"), LibraryRules.removed(old, setOf("Movies")))
    }

    @Test fun firstRunRulesAndProblemMapping() {
        assertTrue(FirstRunRules.wanted(emptyList(), appFolderHasContent = false))
        val appOnly = listOf(SourceItem(1L, SourceKind.Local, "Velox", FirstRunRules.APP_FOLDER_ADDRESS))
        assertTrue(FirstRunRules.wanted(appOnly, appFolderHasContent = false))
        assertFalse(FirstRunRules.wanted(appOnly, appFolderHasContent = true))
        val remote = listOf(SourceItem(2L, SourceKind.Smb, "NAS", "smb://nas.local"))
        assertFalse(FirstRunRules.wanted(remote, appFolderHasContent = false))

        val cert = Certificate("aa", "CN=nas", "2025", "2027")
        val certSrc = SourceItem(2L, SourceKind.Webdav, "DAV", "https://dav", state = SourceState.CertificateUntrusted(cert))
        assertEquals(SourceProblem.CertificateUntrusted(cert), SourceProblem.from(certSrc))
        val localMissing = SourceItem(1L, SourceKind.Local, "Movies", "bookmark:1", state = SourceState.NotFound)
        assertEquals(SourceProblem.FolderGone, SourceProblem.from(localMissing))

        val draft = SourceDraft(SourceKind.Smb, "smb://nas")
        assertEquals(SetupField.Password, SetupProblem.connecting(SourceError.WrongPassword, draft)?.field)
        assertNull(SetupProblem.connecting(SourceError.Cancelled, draft))
        assertFalse(PlaybackProblem.from(SourceError.NotFound)!!.canRetry)
        assertTrue(PlaybackProblem.from(SourceError.Offline)!!.canRetry)

        val ref = FolderRef(1L, "Movies/SciFi")
        assertEquals("SciFi", ref.name)
        assertEquals(FolderRef(1L, "Movies"), ref.parent)
        assertEquals(FolderRef(1L, "Movies/SciFi/4K"), ref.appending("4K"))
    }
}
