package io.github.veloxmediastudio.velox

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UiRulesTest {
    private fun appKotlinRoots(): List<File> = listOf(
        File("shared/kotlin"),
        File("shared/debug/kotlin"),
        File("shared/release/kotlin"),
        File("mobile/kotlin"),
        File("tv/kotlin"),
    ).filter { it.isDirectory }

    @Test fun androidSourcesUseSystemSansFonts() {
        val oldFamily = "Font" + "Family." + "Se" + "rif"
        val offenders = appKotlinRoots().flatMap { root ->
            root.walkTopDown()
                .filter { it.isFile && it.extension == "kt" }
                .filter { file ->
                    val text = file.readText()
                    text.contains(oldFamily) || text.contains(oldFamily.lowercase())
                }
                .map { it.path }
                .toList()
        }
        assertFalse("Old font family references remain: $offenders", offenders.isNotEmpty())
    }

    @Test fun androidSourcesAvoidReflection() {
        val bannedTokens = listOf(
            "Class." + "forName",
            "java.lang." + "reflect",
            "kotlin." + "reflect",
            ".getDeclared" + "Method(",
            ".getDeclared" + "Field(",
            ".getDeclared" + "Constructor(",
            ".get" + "Constructor(",
            ".get" + "Method(",
            ".get" + "Field(",
        )
        val offenders = appKotlinRoots().flatMap { root ->
            root.walkTopDown()
                .filter { it.isFile && it.extension == "kt" && !it.path.contains("/uniffi/") }
                .mapNotNull { file ->
                    val text = file.readText()
                    val hit = bannedTokens.firstOrNull { text.contains(it) }
                    hit?.let { "${file.path} ($it)" }
                }
                .toList()
        }
        assertFalse("Runtime reflection found in Android sources: $offenders", offenders.isNotEmpty())
    }

    @Test fun offlineCloudUsesOutlinedIcon() {
        val oldCloud = "Icons." + "Default." + "Cloud"
        val newCloud = "Icons." + "Outlined." + "Cloud"
        for (name in listOf("ui/screens/DetailScreen.kt", "ui/screens/SeriesScreen.kt")) {
            val text = File("mobile/kotlin/$name").readText()
            assertFalse("$name still uses filled cloud", text.contains(oldCloud))
            assertTrue("$name uses outlined cloud", text.contains(newCloud))
        }
    }
}
