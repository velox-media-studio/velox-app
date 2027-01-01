package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.PosterBadgeChoice
import io.github.veloxmediastudio.velox.data.model.QualityBadge
import io.github.veloxmediastudio.velox.data.model.QualityBadgeRules
import io.github.veloxmediastudio.velox.data.model.QualityOutput
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class QualityBadgesTest {
    @Test fun shownKeepsBothDynamicRangeBadgesOutsidePlayerAndSingleInsidePlayer() {
        val badges = listOf(
            QualityBadge.Uhd4k,
            QualityBadge.DolbyVision,
            QualityBadge.Hdr10Plus,
            QualityBadge.DolbyAtmos,
            QualityBadge.Surround71,
            QualityBadge.FrameRate(60),
        )
        assertEquals(badges, QualityBadgeRules.shown(badges, output = null))
        assertEquals(
            listOf(
                QualityBadge.Uhd4k,
                QualityBadge.DolbyVision,
                QualityBadge.DolbyAtmos,
                QualityBadge.Surround71,
                QualityBadge.FrameRate(60),
            ),
            QualityBadgeRules.shown(badges, output = QualityOutput.Hdr),
        )
    }

    @Test fun compactLimitsToFirstResolutionAndDynamicRange() {
        val badges = listOf(
            QualityBadge.Uhd4k,
            QualityBadge.DolbyVision,
            QualityBadge.Hdr10Plus,
            QualityBadge.DolbyAtmos,
            QualityBadge.Surround51,
        )
        assertEquals(
            listOf(QualityBadge.Uhd4k, QualityBadge.DolbyVision),
            QualityBadgeRules.compact(badges),
        )
    }

    @Test fun posterKeepsOnlyUltraHdAndDynamicRange() {
        val hdSdr = listOf(QualityBadge.Hd1080, QualityBadge.Surround51)
        assertEquals(emptyList<QualityBadge>(), QualityBadgeRules.poster(hdSdr))

        val hdHdr = listOf(QualityBadge.Hd1080, QualityBadge.Hdr10)
        assertEquals(listOf(QualityBadge.Hdr10), QualityBadgeRules.poster(hdHdr))

        val uhdDv = listOf(QualityBadge.Uhd8k, QualityBadge.DolbyVision, QualityBadge.DolbyAtmos)
        assertEquals(listOf(QualityBadge.Uhd8k, QualityBadge.DolbyVision), QualityBadgeRules.poster(uhdDv))
    }

    @Test fun plainTitleOnlyReturnedWhenBadgesEmpty() {
        assertNull(QualityBadgeRules.plainTitle(listOf(QualityBadge.Uhd4k), "movie.mkv"))
        assertEquals("movie.mkv", QualityBadgeRules.plainTitle(emptyList(), "movie.mkv"))
        assertEquals("—", QualityBadgeRules.plainTitle(emptyList(), "   "))
    }

    @Test fun shortTextHidesLosslessChannelsAndFrameRate() {
        assertEquals("4K", QualityBadge.Uhd4k.shortText)
        assertEquals("DV", QualityBadge.DolbyVision.shortText)
        assertEquals("HDR", QualityBadge.Hdr10.shortText)
        assertEquals("Atmos", QualityBadge.DolbyAtmos.shortText)
        assertNull(QualityBadge.TrueHd.shortText)
        assertNull(QualityBadge.DtsHd.shortText)
        assertNull(QualityBadge.Surround71.shortText)
        assertNull(QualityBadge.FrameRate(60).shortText)
    }

    @Test fun fromMetadataMapsCommonSpecs() {
        val meta = FileMetadata(
            width = 3840,
            height = 2160,
            hdrFormat = HdrFormat.DolbyVision,
            audioCodec = "TrueHD Atmos",
            audioChannels = 8,
        )
        assertEquals(
            listOf(
                QualityBadge.Uhd4k,
                QualityBadge.DolbyVision,
                QualityBadge.DolbyAtmos,
                QualityBadge.Surround71,
            ),
            QualityBadgeRules.fromMetadata(meta),
        )
    }

    @Test fun posterBadgeChoiceRoundTrips() {
        assertEquals(PosterBadgeChoice.Off, PosterBadgeChoice.fromStored(null))
        assertEquals(PosterBadgeChoice.Off, PosterBadgeChoice.fromStored("off"))
        assertEquals(PosterBadgeChoice.UhdAndHdr, PosterBadgeChoice.fromStored("uhdAndHDR"))
        assertEquals(PosterBadgeChoice.Off, PosterBadgeChoice.fromStored("unknown"))
    }
}
