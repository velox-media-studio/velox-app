package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.DatabaseTable
import io.github.veloxmediastudio.velox.data.model.DatabaseUsage
import io.github.veloxmediastudio.velox.data.model.StorageItem
import io.github.veloxmediastudio.velox.data.model.StorageKind
import io.github.veloxmediastudio.velox.data.model.StorageRules
import io.github.veloxmediastudio.velox.data.model.StorageUsage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StorageRulesTest {
    private fun database(tables: Int) = DatabaseUsage(
        fileBytes = 1_000L,
        walBytes = 10L,
        otherBytes = 1L,
        freeBytes = 100L,
        tables = (1..tables).map { DatabaseTable("t$it", (100 - it).toLong()) },
        unreadable = false,
    )

    @Test
    fun emptyKindsAreLeftOutButTheDatabaseAndCachesStay() {
        val usage = StorageUsage(
            items = listOf(
                StorageItem(StorageKind.App, 5L, 1L),
                StorageItem(StorageKind.Database, 0L, 0L),
                StorageItem(StorageKind.Images, 0L, 0L),
                StorageItem(StorageKind.Subtitles, 0L, 0L),
                StorageItem(StorageKind.Other, 3L, 2L),
            ),
            totalBytes = 8L,
            database = database(0),
        )
        assertEquals(
            listOf(StorageKind.App, StorageKind.Database, StorageKind.Images, StorageKind.Other),
            StorageRules.shown(usage).map { it.kind },
        )
    }

    @Test
    fun onlyCachesCanBeCleared() {
        assertTrue(StorageRules.clearable(StorageKind.Images))
        assertTrue(StorageRules.clearable(StorageKind.Previews))
        for (kind in listOf(StorageKind.App, StorageKind.Database, StorageKind.Documents, StorageKind.Other)) {
            assertFalse(kind.name, StorageRules.clearable(kind))
        }
    }

    @Test
    fun tablesBeyondTheListedOnesBecomeOneLine() {
        val (named, rest) = StorageRules.tables(database(StorageRules.LISTED_TABLES + 3))
        assertEquals(StorageRules.LISTED_TABLES, named.size)
        assertEquals("t1", named.first().name)
        assertEquals(3, rest!!.first)
        assertEquals((100L - 9) + (100L - 10) + (100L - 11), rest.second)

        val (all, none) = StorageRules.tables(database(2))
        assertEquals(2, all.size)
        assertNull(none)
        assertEquals(1_011L, database(0).totalBytes)
    }
}
