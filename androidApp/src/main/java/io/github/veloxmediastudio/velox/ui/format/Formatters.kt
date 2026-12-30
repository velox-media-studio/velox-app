package io.github.veloxmediastudio.velox.ui.format

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import io.github.veloxmediastudio.velox.R
import java.util.Locale
import kotlin.math.ceil
import kotlin.math.roundToInt

data class FormatStrings(
    val durationHoursMinutes: String,
    val durationHours: String,
    val durationMinutes: String,
    val remainingMinutes: String,
    val remainingSeconds: String,
    val remainingHoursMinutes: String,
    val remainingHours: String,
    val fileSizeGb: String,
    val fileSizeMb: String,
    val fileSizeKb: String,
    val fileSizeBytes: String,
    val episodeSeasonLabel: String,
    val episodeShort: String,
    val seasonLabel: String,
    val channelMono: String,
    val channelStereo: String,
    val channelCount: String,
    val specDolbyVision: String,
    val specAtmos: String,
    val seasonSpecial: String,
    val reconnect: String,
    val offlineVersionLabel: String,
    val offlineCannotPlay: String,
    val versionSourceDescriptionOffline: String,
    val offlineNoticeSource: String,
    val offlineNoticeSourceNoDate: String,
    val offlineNoticeMovieProgress: String,
    val offlineNoticeSeriesProgress: String,
    val offlineNoticePlay: String,
    val play: String,
    val replay: String,
    val continueFrom: String,
)

@Composable
fun rememberFormatStrings(): FormatStrings = FormatStrings(
    durationHoursMinutes = stringResource(R.string.duration_hours_minutes),
    durationHours = stringResource(R.string.duration_hours),
    durationMinutes = stringResource(R.string.duration_minutes),
    remainingMinutes = stringResource(R.string.remaining_minutes),
    remainingSeconds = stringResource(R.string.remaining_seconds),
    remainingHoursMinutes = stringResource(R.string.remaining_hours_minutes),
    remainingHours = stringResource(R.string.remaining_hours),
    fileSizeGb = stringResource(R.string.file_size_gb),
    fileSizeMb = stringResource(R.string.file_size_mb),
    fileSizeKb = stringResource(R.string.file_size_kb),
    fileSizeBytes = stringResource(R.string.file_size_bytes),
    episodeSeasonLabel = stringResource(R.string.episode_season_label),
    episodeShort = stringResource(R.string.episode_short),
    seasonLabel = stringResource(R.string.season_label),
    channelMono = stringResource(R.string.channel_mono),
    channelStereo = stringResource(R.string.channel_stereo),
    channelCount = stringResource(R.string.channel_count),
    specDolbyVision = stringResource(R.string.spec_dolby_vision),
    specAtmos = stringResource(R.string.spec_atmos),
    seasonSpecial = stringResource(R.string.season_special),
    reconnect = stringResource(R.string.reconnect),
    offlineVersionLabel = stringResource(R.string.offline_version_label),
    offlineCannotPlay = stringResource(R.string.offline_cannot_play),
    versionSourceDescriptionOffline = stringResource(R.string.version_source_description_offline),
    offlineNoticeSource = stringResource(R.string.offline_notice_source),
    offlineNoticeSourceNoDate = stringResource(R.string.offline_notice_source_no_date),
    offlineNoticeMovieProgress = stringResource(R.string.offline_notice_movie_progress),
    offlineNoticeSeriesProgress = stringResource(R.string.offline_notice_series_progress),
    offlineNoticePlay = stringResource(R.string.offline_notice_play),
    play = stringResource(R.string.play),
    replay = stringResource(R.string.replay),
    continueFrom = stringResource(R.string.continue_from),
)

internal fun String.args(vararg args: Any): String = String.format(Locale.ROOT, this, *args)

fun formatDuration(durationMs: Long?, strings: FormatStrings): String {
    if (durationMs == null || durationMs <= 0) return ""
    val totalMinutes = (durationMs / 60_000.0).roundToInt().coerceAtLeast(1)
    val hours = totalMinutes / 60
    val minutes = totalMinutes % 60
    return when {
        hours > 0 && minutes > 0 -> strings.durationHoursMinutes.args(hours, minutes)
        hours > 0 -> strings.durationHours.args(hours)
        else -> strings.durationMinutes.args(minutes)
    }
}

fun formatRemaining(remainingMs: Long, strings: FormatStrings): String {
    val safe = remainingMs.coerceAtLeast(0)
    if (safe < 60_000) {
        val seconds = ceil(safe / 1000.0).toInt().coerceAtLeast(1)
        return strings.remainingSeconds.args(seconds)
    }
    val totalMinutes = ceil(safe / 60_000.0).toLong().coerceAtLeast(1)
    val hours = totalMinutes / 60
    val minutes = totalMinutes % 60
    return when {
        hours > 0 && minutes > 0 -> strings.remainingHoursMinutes.args(hours, minutes)
        hours > 0 -> strings.remainingHours.args(hours)
        else -> strings.remainingMinutes.args(totalMinutes)
    }
}

fun formatRemaining(progress: io.github.veloxmediastudio.velox.data.model.PlaybackProgress, strings: FormatStrings): String =
    formatRemaining(progress.durationMs - progress.positionMs, strings)

private fun oneDecimal(value: Double): String {
    val text = String.format(Locale.ROOT, "%.1f", value)
    return if (text.endsWith(".0")) text.dropLast(2) else text
}

fun formatFileSize(bytes: Long, strings: FormatStrings): String {
    val safe = bytes.coerceAtLeast(0)
    return when {
        safe >= 1_000_000_000L -> strings.fileSizeGb.args(oneDecimal(safe / 1_000_000_000.0))
        safe >= 1_000_000L -> strings.fileSizeMb.args(oneDecimal(safe / 1_000_000.0))
        safe >= 1_000L -> strings.fileSizeKb.args(oneDecimal(safe / 1_000.0))
        else -> strings.fileSizeBytes.args(safe)
    }
}

fun formatEpisodeLabel(season: Int, episode: Int, strings: FormatStrings): String =
    strings.episodeSeasonLabel.args(season, episode)

fun formatEpisodeNumber(episode: Int, strings: FormatStrings): String =
    strings.episodeShort.args(episode)

fun formatSeasonLabel(season: Int, strings: FormatStrings): String =
    strings.seasonLabel.args(season)

fun formatClock(totalSeconds: Long): String {
    val t = totalSeconds.coerceAtLeast(0)
    val h = t / 3600
    val m = (t % 3600) / 60
    val s = t % 60
    return if (h > 0) {
        String.format(Locale.ROOT, "%d:%02d:%02d", h, m, s)
    } else {
        String.format(Locale.ROOT, "%d:%02d", m, s)
    }
}
