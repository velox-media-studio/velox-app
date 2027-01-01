package io.github.veloxmediastudio.velox

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UiRulesTest {
    @Test fun androidSourcesUseSystemSansFonts() {
        val oldFamily = "Font" + "Family." + "Se" + "rif"
        val root = File("src/main/java")
        val offenders = root.walkTopDown()
            .filter { it.isFile && it.extension == "kt" }
            .filter { file ->
                val text = file.readText()
                text.contains(oldFamily) || text.contains(oldFamily.lowercase())
            }
            .map { it.relativeTo(root).path }
            .toList()
        assertFalse("Old font family references remain: $offenders", offenders.isNotEmpty())
    }

    @Test fun offlineCloudUsesOutlinedIcon() {
        val oldCloud = "Icons." + "Default." + "Cloud"
        val newCloud = "Icons." + "Outlined." + "Cloud"
        for (name in listOf("ui/screens/DetailScreen.kt", "ui/screens/SeriesScreen.kt")) {
            val text = File("src/main/java/io/github/veloxmediastudio/velox/$name").readText()
            assertFalse("$name still uses filled cloud", text.contains(oldCloud))
            assertTrue("$name uses outlined cloud", text.contains(newCloud))
        }
    }
}
