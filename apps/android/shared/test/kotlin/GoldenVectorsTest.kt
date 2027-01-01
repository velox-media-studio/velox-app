package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.FolderPicks
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceSetupRules
import io.github.veloxmediastudio.velox.player.PlayerGestureMachine
import io.github.veloxmediastudio.velox.player.SpeedScale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Verifies Android's pure Kotlin rules against the shared cross-platform golden
 * test vectors in `tests/vectors/` (shared with Rust and Apple/Swift).
 */
class GoldenVectorsTest {
    private fun readVector(name: String): Map<String, Any?> {
        val candidates = listOf(
            File("../../tests/vectors/$name"),
            File("../tests/vectors/$name"),
            File("tests/vectors/$name"),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("Golden vector file not found: $name (cwd=${File(".").absolutePath})")
        @Suppress("UNCHECKED_CAST")
        return MiniJson.parse(file.readText(Charsets.UTF_8)) as Map<String, Any?>
    }

    @Test
    fun sourceSetupRulesMatchGoldenVectors() {
        val root = readVector("source_setup_rules.json")

        for (item in root.list("login")) {
            val kind = if (item.bool("is_smb")) SourceKind.Smb else SourceKind.Webdav
            val (domain, username) = SourceSetupRules.login(kind, item.str("input"))
            assertEquals("domain for ${item.str("input")}", item.optStr("domain"), domain)
            assertEquals("username for ${item.str("input")}", item.optStr("username"), username)
        }

        for (item in root.list("host")) {
            assertEquals(
                "host for ${item.str("address")}",
                item.str("host"),
                SourceSetupRules.host(item.str("address")),
            )
        }

        for (item in root.list("grouped_fingerprint")) {
            assertEquals(
                "fingerprint for ${item.str("input")}",
                item.str("expected"),
                SourceSetupRules.groupedFingerprint(item.str("input")),
            )
        }

        for (item in root.list("is_unencrypted")) {
            val kind = if (item.bool("is_webdav")) SourceKind.Webdav else SourceKind.Smb
            assertEquals(
                "isUnencrypted for ${item.str("address")}",
                item.bool("expected"),
                SourceSetupRules.isUnencrypted(kind, item.str("address")),
            )
        }

        for (item in root.list("folder_picks")) {
            var picks = FolderPicks()
            for (op in item.list("ops")) {
                picks = picks.set(op.str("path"), op.bool("picked"))
            }
            val expected = item.strList("expected").sorted()
            assertEquals(item.str("name"), expected, picks.paths.sorted())
        }
    }

    @Test
    fun speedScaleMatchesGoldenVectors() {
        val root = readVector("speed_scale.json")

        for (item in root.list("hold_rate")) {
            assertEquals(item.dbl("expected"), SpeedScale.holdRate(item.dbl("current")), 1e-6)
        }
        for (item in root.list("rate_to_position")) {
            assertEquals(item.dbl("expected"), SpeedScale.positionOf(item.dbl("rate")), 1e-5)
        }
        for (item in root.list("rate_to_slider")) {
            assertEquals(item.dbl("expected"), SpeedScale.rateToSlider(item.dbl("rate")).toDouble(), 1e-5)
        }
        for (item in root.list("position_to_rate")) {
            assertEquals(item.dbl("expected"), SpeedScale.rateAt(item.dbl("position")), 1e-6)
        }
        for (item in root.list("slider_to_rate")) {
            assertEquals(item.dbl("expected"), SpeedScale.sliderToRate(item.dbl("fraction").toFloat()), 1e-6)
        }
        for (item in root.list("step_rate")) {
            assertEquals(item.dbl("expected"), SpeedScale.step(item.dbl("rate"), item.bool("up")), 1e-6)
        }
        for (item in root.list("format_rate")) {
            assertEquals(item.str("expected"), SpeedScale.formatRate(item.dbl("rate")))
        }
    }

    @Test
    fun playerGesturesMatchGoldenVectors() {
        val root = readVector("player_gestures.json")

        for (scenario in root.list("scenarios")) {
            val name = scenario.str("name")
            val ctxObj = scenario.obj("context")
            val ctx = PlayerGestureMachine.Context(
                width = ctxObj.dbl("width"),
                height = ctxObj.dbl("height"),
                durationMs = ctxObj.long("duration_ms"),
                positionMs = ctxObj.long("position_ms"),
                rate = ctxObj.dbl("rate"),
                controlsVisible = ctxObj.bool("controls_visible"),
                locked = ctxObj.bool("locked"),
            )
            val machine = PlayerGestureMachine()
            for ((idx, step) in scenario.list("steps").withIndex()) {
                val at = step.dbl("at")
                val actual = when (step.str("op")) {
                    "down" -> machine.down(PlayerGestureMachine.Point(step.dbl("x"), step.dbl("y")), at, ctx)
                    "move" -> machine.move(PlayerGestureMachine.Point(step.dbl("x"), step.dbl("y")), at)
                    "up" -> machine.up(PlayerGestureMachine.Point(step.dbl("x"), step.dbl("y")), at)
                    "tick" -> machine.tick(at)
                    "cancel" -> machine.cancel()
                    else -> error("unknown gesture op: ${step.str("op")}")
                }
                val expected = step.list("expected")
                assertEquals("$name step $idx action count", expected.size, actual.size)
                for (i in expected.indices) {
                    assertActionMatches("$name step $idx action $i", expected[i], actual[i])
                }
            }
        }
    }

    private fun assertActionMatches(
        label: String,
        expected: Map<String, Any?>,
        actual: PlayerGestureMachine.Action,
    ) {
        when (val type = expected.str("type")) {
            "show_controls" -> assertEquals(label, PlayerGestureMachine.Action.ShowControls, actual)
            "hide_controls" -> assertEquals(label, PlayerGestureMachine.Action.HideControls, actual)
            "toggle_play_pause" -> assertEquals(label, PlayerGestureMachine.Action.TogglePlayPause, actual)
            "skip" -> assertEquals(
                label,
                PlayerGestureMachine.Action.Skip(expected.long("seconds").toInt(), expected.long("total").toInt()),
                actual,
            )
            "hold_began" -> {
                assertTrue(label, actual is PlayerGestureMachine.Action.HoldBegan)
                assertEquals(label, expected.dbl("rate"), (actual as PlayerGestureMachine.Action.HoldBegan).rate, 1e-6)
            }
            "hold_ended" -> {
                assertTrue(label, actual is PlayerGestureMachine.Action.HoldEnded)
                assertEquals(label, expected.dbl("restore"), (actual as PlayerGestureMachine.Action.HoldEnded).restore, 1e-6)
            }
            "seek_moved" -> assertEquals(
                label,
                PlayerGestureMachine.Action.SeekMoved(expected.long("target_ms"), expected.long("offset_ms")),
                actual,
            )
            "seek_ended" -> assertEquals(
                label,
                PlayerGestureMachine.Action.SeekEnded(expected.long("target_ms")),
                actual,
            )
            "seek_cancelled" -> assertEquals(label, PlayerGestureMachine.Action.SeekCancelled, actual)
            "brightness_began" -> assertEquals(label, PlayerGestureMachine.Action.BrightnessBegan, actual)
            "brightness" -> {
                assertTrue(label, actual is PlayerGestureMachine.Action.Brightness)
                assertEquals(label, expected.dbl("delta"), (actual as PlayerGestureMachine.Action.Brightness).delta, 1e-5)
            }
            "volume_began" -> assertEquals(label, PlayerGestureMachine.Action.VolumeBegan, actual)
            "volume" -> {
                assertTrue(label, actual is PlayerGestureMachine.Action.Volume)
                assertEquals(label, expected.dbl("delta"), (actual as PlayerGestureMachine.Action.Volume).delta, 1e-5)
            }
            "reveal_unlock" -> assertEquals(label, PlayerGestureMachine.Action.RevealUnlock, actual)
            else -> error("unknown expected action type: $type")
        }
    }
}

@Suppress("UNCHECKED_CAST")
private fun Map<String, Any?>.list(key: String): List<Map<String, Any?>> =
    this.getValue(key) as List<Map<String, Any?>>

@Suppress("UNCHECKED_CAST")
private fun Map<String, Any?>.strList(key: String): List<String> =
    this.getValue(key) as List<String>

@Suppress("UNCHECKED_CAST")
private fun Map<String, Any?>.obj(key: String): Map<String, Any?> =
    this.getValue(key) as Map<String, Any?>

private fun Map<String, Any?>.str(key: String): String = this.getValue(key) as String
private fun Map<String, Any?>.optStr(key: String): String? = this[key] as String?
private fun Map<String, Any?>.bool(key: String): Boolean = this.getValue(key) as Boolean
private fun Map<String, Any?>.dbl(key: String): Double = (this.getValue(key) as Number).toDouble()
private fun Map<String, Any?>.long(key: String): Long = (this.getValue(key) as Number).toLong()

/** Zero-dependency JSON parser for JVM unit tests (avoids stubbed android.jar org.json). */
private class MiniJson(private val text: String) {
    private var pos = 0

    companion object {
        fun parse(text: String): Any? = MiniJson(text).parseValue()
    }

    private fun skipWs() {
        while (pos < text.length && text[pos].isWhitespace()) pos++
    }

    private fun parseValue(): Any? {
        skipWs()
        return when (val ch = text[pos]) {
            '{' -> parseObject()
            '[' -> parseArray()
            '"' -> parseString()
            't' -> { pos += 4; true }
            'f' -> { pos += 5; false }
            'n' -> { pos += 4; null }
            else -> if (ch == '-' || ch.isDigit()) parseNumber() else error("unexpected char '$ch' at $pos")
        }
    }

    private fun parseObject(): Map<String, Any?> {
        pos++ // '{'
        val map = LinkedHashMap<String, Any?>()
        skipWs()
        if (text[pos] == '}') { pos++; return map }
        while (true) {
            skipWs()
            val key = parseString()
            skipWs()
            require(text[pos++] == ':')
            map[key] = parseValue()
            skipWs()
            when (text[pos++]) {
                ',' -> continue
                '}' -> return map
                else -> error("expected ',' or '}' at $pos")
            }
        }
    }

    private fun parseArray(): List<Any?> {
        pos++ // '['
        val list = ArrayList<Any?>()
        skipWs()
        if (text[pos] == ']') { pos++; return list }
        while (true) {
            list.add(parseValue())
            skipWs()
            when (text[pos++]) {
                ',' -> continue
                ']' -> return list
                else -> error("expected ',' or ']' at $pos")
            }
        }
    }

    private fun parseString(): String {
        require(text[pos++] == '"')
        val sb = StringBuilder()
        while (true) {
            val ch = text[pos++]
            if (ch == '"') return sb.toString()
            if (ch == '\\') {
                when (val esc = text[pos++]) {
                    '"', '\\', '/' -> sb.append(esc)
                    'b' -> sb.append('\b')
                    'f' -> sb.append('\u000C')
                    'n' -> sb.append('\n')
                    'r' -> sb.append('\r')
                    't' -> sb.append('\t')
                    'u' -> {
                        val hex = text.substring(pos, pos + 4)
                        pos += 4
                        sb.append(hex.toInt(16).toChar())
                    }
                    else -> error("bad escape \\$esc")
                }
            } else {
                sb.append(ch)
            }
        }
    }

    private fun parseNumber(): Number {
        val start = pos
        if (text[pos] == '-') pos++
        while (pos < text.length && text[pos].isDigit()) pos++
        var isFloat = false
        if (pos < text.length && text[pos] == '.') {
            isFloat = true
            pos++
            while (pos < text.length && text[pos].isDigit()) pos++
        }
        if (pos < text.length && (text[pos] == 'e' || text[pos] == 'E')) {
            isFloat = true
            pos++
            if (pos < text.length && (text[pos] == '+' || text[pos] == '-')) pos++
            while (pos < text.length && text[pos].isDigit()) pos++
        }
        val raw = text.substring(start, pos)
        return if (isFloat) raw.toDouble() else raw.toLong()
    }
}
