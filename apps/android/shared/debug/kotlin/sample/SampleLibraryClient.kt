package io.github.veloxmediastudio.velox.sample

import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.model.Artwork
import io.github.veloxmediastudio.velox.data.model.Credit
import io.github.veloxmediastudio.velox.data.model.Episode
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.data.model.LibraryEntryType
import io.github.veloxmediastudio.velox.data.model.LibraryFile
import io.github.veloxmediastudio.velox.data.model.MediaQuality
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.model.Person
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.data.recomputeNextUp
import java.io.IOException
import kotlinx.coroutines.delay

class SampleLibraryClient(private val scenario: String?) : LibraryClient {
    private val movies = mutableMapOf<Long, MovieDetail>()
    private val shows = mutableMapOf<Long, ShowDetail>()

    private suspend fun maybeSuspend() {
        when (scenario) {
            "loading" -> delay(120_000)
            "error" -> throw IOException("sample failure")
        }
    }

    private fun nowEpoch(): Long = System.currentTimeMillis() / 1000

    override suspend fun libraryEntries(): List<LibraryEntry> {
        maybeSuspend()
        val ids = listOf(1L, 9L, 8L, 4L, 6L, 10L, 11L, 14L)
        return ids.map { id ->
            if (id == 9L || id == 10L) {
                val show = stubbedShow(id)
                LibraryEntry(id, LibraryEntryType.Show, show.show.title, show.artwork ?: Artwork())
            } else {
                val movie = stubbedMovie(id)
                LibraryEntry(id, LibraryEntryType.Movie, movie.movie.title, movie.artwork ?: Artwork())
            }
        }
    }

    override suspend fun movieDetail(id: Long): MovieDetail {
        maybeSuspend()
        val resolved = if (id == 0L) resolveMovieScenario() else id
        val base = movies.getOrPut(resolved) { buildMovie(resolved) }
        return applyMovieCase(base)
    }

    override suspend fun showDetail(id: Long): ShowDetail {
        maybeSuspend()
        val resolved = if (id == 0L) resolveShowScenario() else id
        val base = shows.getOrPut(resolved) {
            if (resolved == 9L && (scenario == "manyEpisodes" || scenario == "thousandEpisodes")) {
                manyEpisodesShow()
            } else {
                buildShow(resolved)
            }
        }
        return recomputeNextUp(applyShowCase(base))
    }

    override suspend fun setMovieWatched(id: Long, watched: Boolean): MovieDetail {
        maybeSuspend()
        if (scenario == "markFail") throw IOException("sample save failure")
        val resolved = if (id == 0L) resolveMovieScenario() else id
        val base = movies.getOrPut(resolved) { buildMovie(resolved) }
        var updated = applyMovieCase(base)
        if (watched) {
            val duration = updated.movie.runtimeMs ?: updated.progress?.durationMs ?: 0L
            val fileId = updated.progress?.fileId
                ?: updated.versions.firstOrNull { it.available }?.file?.id
                ?: updated.versions.firstOrNull()?.file?.id
            updated = updated.copy(
                progress = PlaybackProgress(
                    positionMs = duration,
                    durationMs = duration,
                    watched = true,
                    fileId = fileId,
                    updatedAtEpochSec = nowEpoch(),
                ),
                versions = updated.versions.map { it.copy(resumePositionMs = 0L) },
            )
        } else {
            updated = updated.copy(
                progress = null,
                versions = updated.versions.map { it.copy(resumePositionMs = 0L) },
            )
        }
        movies[resolved] = updated
        return updated
    }

    override suspend fun setShowWatched(id: Long, watched: Boolean): ShowDetail {
        maybeSuspend()
        if (scenario == "markFail") throw IOException("sample save failure")
        val resolved = if (id == 0L) resolveShowScenario() else id
        val base = shows.getOrPut(resolved) { buildShow(resolved) }
        var updated = applyShowCase(base)
        val stamp = nowEpoch()
        updated = updated.copy(seasons = updated.seasons.mapIndexed { seasonIndex, season ->
            season.copy(episodes = season.episodes.mapIndexed { episodeIndex, item ->
                val progress = if (watched) {
                    val duration = item.episode.runtimeMs ?: item.progress?.durationMs ?: 0L
                    PlaybackProgress(
                        positionMs = duration,
                        durationMs = duration,
                        watched = true,
                        fileId = item.fileId ?: item.file?.id,
                        updatedAtEpochSec = stamp + (seasonIndex * 100 + episodeIndex),
                    )
                } else null
                item.copy(progress = progress)
            })
        })
        updated = recomputeNextUp(updated)
        shows[resolved] = updated
        return updated
    }

    private fun resolveMovieScenario(): Long = when (scenario) {
        "noBackdrop", "posterOnly" -> 2L
        "poster" -> 13L
        "noArtwork" -> 13L
        "noart" -> 14L
        "noOverview" -> 3L
        "noCast", "duplicateCast", "dualRole" -> 4L
        "singleVersion", "originalOnly" -> 5L
        "multiVersion", "mixedOffline", "voff" -> 1L
        "watched" -> 18L
        "unwatched" -> 11L
        "offline", "off", "sourceOffline" -> 1L
        "longTitle" -> 1L
        "englishLongTitle" -> 2L
        "whiteTitle" -> 1L
        "colorTitle" -> 6L
        "watching" -> 1L
        else -> 1L
    }

    private fun resolveShowScenario(): Long = when (scenario) {
        "singleSeason", "manyEpisodes", "thousandEpisodes", "allWatched", "showOffline", "seriesOff", "emptySeries",
        "seriesNoart", "noart" -> 9L
        "multiSeason", "seriesPoster", "poster" -> 10L
        "twelveSeasons" -> 12L
        else -> 9L
    }

    private fun applyMovieCase(detail: MovieDetail): MovieDetail {
        val base = detail
        val art = base.artwork ?: Artwork()
        val titleMatch = Regex("^title_(zh|en)_(\\d+)$").matchEntire(scenario.orEmpty())
        if (titleMatch != null) {
            val length = titleMatch.groupValues[2].toInt().coerceIn(1, 12)
            val title = if (titleMatch.groupValues[1] == "zh") {
                "雾港长夜信号灯下守望者海边来信".take(length)
            } else {
                "jHarborFogNight".take(length)
            }
            return base.copy(
                movie = base.movie.copy(title = title, originalTitle = null),
                artwork = Artwork(null, null, null),
                progress = null,
                versions = base.versions.map { it.copy(resumePositionMs = 0L) },
            )
        }
        return when (scenario) {
            "noBackdrop", "posterOnly", "poster" -> base.copy(artwork = art.copy(backdropKey = null))
            "noArtwork", "noart" -> base.copy(artwork = Artwork(null, null, null))
            "noOverview" -> base.copy(movie = base.movie.copy(overview = null))
            "noCast" -> base.copy(people = emptyList())
            "duplicateCast", "dualRole" -> base.copy(
                people = listOf(
                    Credit(Person(7001, "沈叙"), role = "director", department = "Directing", order = 0),
                    Credit(Person(7001, "沈叙"), role = "cast", department = "Acting", order = 1),
                    Credit(Person(7002, "何未"), role = "cast", department = "Acting", order = 2),
                ),
            )
            "singleVersion", "originalOnly" -> base.copy(
                versions = base.versions.take(1),
                progress = base.progress?.copy(fileId = base.versions.firstOrNull()?.file?.id),
            )
            "multiVersion" -> base
            "mixedOffline", "voff" -> if (base.versions.size > 1) base.copy(
                versions = base.versions.mapIndexed { index, version ->
                    if (index == 0) {
                        version.copy(sourceName = "老家 WebDAV", available = false, sourceAvailable = false)
                    } else {
                        version.copy(sourceName = "客厅 NAS", available = true, sourceAvailable = true)
                    }
                },
                progress = base.progress?.copy(fileId = base.versions.first().file.id),
                sourceLastConnected = "12 月 26 日",
            ) else base
            "unwatched" -> base.copy(
                progress = null,
                versions = base.versions.map { it.copy(resumePositionMs = 0L) },
            )
            "watched" -> {
                val duration = base.movie.runtimeMs ?: 0L
                base.copy(
                    progress = PlaybackProgress(duration, duration, true, base.versions.firstOrNull()?.file?.id, 1_759_000_000),
                    versions = base.versions.map { it.copy(resumePositionMs = 0L) },
                )
            }
            "offline", "off", "sourceOffline" -> base.copy(
                versions = base.versions.map {
                    it.copy(sourceName = "老家 WebDAV", sourceAvailable = false, available = false)
                },
                progress = base.progress?.copy(fileId = base.versions.first().file.id),
                sourceLastConnected = "12 月 26 日",
            )
            "longTitle" -> base.copy(
                movie = base.movie.copy(
                    title = "在世界尽头等待最后一班开往春天的慢车",
                    originalTitle = "THE LAST SLOW TRAIN TO SPRING",
                ),
                artwork = art.copy(logoKey = null),
            )
            "englishLongTitle" -> base.copy(
                movie = base.movie.copy(
                    title = "A Very Long English Title That Wraps Across Lines",
                    originalTitle = "A Very Long English Title That Wraps Across Lines",
                ),
                artwork = art.copy(logoKey = null),
                progress = null,
                versions = base.versions.map { it.copy(resumePositionMs = 0L) },
            )
            "whiteTitle" -> base.copy(
                movie = base.movie.copy(title = "雾港"),
                artwork = art.copy(logoKey = "logo_white"),
            )
            "colorTitle" -> base.copy(
                movie = base.movie.copy(title = "青鸟与齿轮"),
                artwork = art.copy(logoKey = "logo_color"),
                progress = null,
                versions = base.versions.map { it.copy(resumePositionMs = 0L) },
            )
            else -> base
        }
    }

    private fun applyShowCase(detail: ShowDetail): ShowDetail {
        val base = detail
        fun clearStills(d: ShowDetail): ShowDetail = d.copy(seasons = d.seasons.map { season ->
            season.copy(episodes = season.episodes.map { it.copy(stillKey = null) })
        })
        return when (scenario) {
            "noBackdrop", "posterOnly", "seriesPoster", "poster" -> clearStills(base).copy(
                artwork = (base.artwork ?: Artwork()).copy(backdropKey = null),
            )
            "noArtwork", "seriesNoart", "noart" -> clearStills(base).copy(artwork = Artwork(null, null, null))
            "singleSeason" -> base.copy(seasons = base.seasons.take(1))
            "allWatched" -> {
                var stamp = 1_760_000_000L
                base.copy(seasons = base.seasons.map { season ->
                    season.copy(episodes = season.episodes.map { item ->
                        val duration = item.episode.runtimeMs ?: 0L
                        stamp++
                        item.copy(
                            progress = PlaybackProgress(
                                duration, duration, true,
                                item.fileId ?: item.file?.id,
                                stamp,
                            ),
                        )
                    })
                })
            }
            "showOffline", "seriesOff", "off" -> base.copy(
                seasons = base.seasons.map { season ->
                    season.copy(episodes = season.episodes.map {
                        it.copy(available = false, sourceName = "老家 WebDAV")
                    })
                },
                sourceLastConnected = "12 月 26 日",
            )
            "emptySeries" -> base.copy(seasons = emptyList())
            else -> base
        }
    }

    private fun artFor(id: Long): Artwork {
        val key = when (id) {
            1L -> "art_fog"; 2L -> "art_route"; 3L -> "art_ferry"; 4L -> "art_crater"
            5L -> "art_salt"; 6L -> "art_gear"; 7L -> "art_kite"; 8L -> "art_garden"
            9L -> "art_signal"; 10L -> "art_lantern"; 11L -> "art_booth"; 12L -> "art_camp"
            13L -> "art_snow"; 14L -> "art_tunnel"; 15L -> "art_sea"; 16L -> "art_whale"
            17L -> "art_well"; 18L -> "art_clock"
            else -> "art_fog"
        }
        val logo = when (id) {
            1L -> "logo_fog"
            10L -> "logo_lantern"
            else -> null
        }
        return Artwork(posterKey = key, backdropKey = key, logoKey = logo)
    }

    private fun cast(vararg names: String): List<Credit> = names.mapIndexed { index, name ->
        Credit(
            person = Person(1000L + index, name),
            role = "cast",
            department = "Acting",
            character = null,
            order = index,
        )
    }

    private fun qualitiesFor(sourceName: String, available: Boolean, bitrateMbps: Double): List<MediaQuality> {
        val list = mutableListOf(
            MediaQuality(id = "original", bitrateMbps = bitrateMbps, labelKey = null, directPlay = true),
        )
        if (available && sourceName.contains("Jellyfin")) {
            list += MediaQuality("1080p", 12.0, "detail.quality.1080", false)
            list += MediaQuality("720p", 4.0, "detail.quality.720", false)
            list += MediaQuality("480p", 1.5, "detail.quality.480", false)
        }
        return list
    }

    private fun makeVersion(
        movieId: Long,
        index: Int,
        locator: String,
        sizeGB: Double,
        width: Int,
        height: Int,
        hdr: HdrFormat,
        audioCodec: String,
        channels: Int,
        runtimeSec: Long,
        sourceName: String,
        sourceAvailable: Boolean = true,
        available: Boolean = true,
        resumePositionMs: Long? = null,
        bitrateMbps: Double? = null,
    ): MovieVersion {
        val computedBitrate = bitrateMbps ?: ((sizeGB * 8_000) / maxOf(runtimeSec, 1).toDouble())
        val fileId = movieId * 1000 + index
        return MovieVersion(
            file = LibraryFile(
                id = fileId,
                sourceId = if (index == 1) 2L else 1L,
                locator = locator,
                metadata = FileMetadata(
                    sizeBytes = (sizeGB * 1_000_000_000.0).toLong(),
                    durationMs = runtimeSec * 1000L,
                    width = width,
                    height = height,
                    videoCodec = "hevc",
                    hdrFormat = hdr,
                    audioCodec = audioCodec,
                    audioChannels = channels,
                ),
            ),
            sourceName = sourceName,
            sourceAvailable = sourceAvailable,
            available = available,
            manualLink = false,
            resumePositionMs = resumePositionMs,
            qualities = qualitiesFor(sourceName, sourceAvailable && available, computedBitrate),
            audioTracks = listOf(
                when {
                    audioCodec == "atmos" -> "国语 全景声 7.1"
                    channels >= 6 -> "国语 5.1"
                    channels == 2 -> "国语 立体声"
                    else -> "国语"
                },
            ),
            subtitleTracks = listOf("简英双语"),
        )
    }

    private fun progressFor(fileId: Long?, positionMs: Long, durationMs: Long, watched: Boolean, updatedAt: Long? = 1_760_000_000L) =
        PlaybackProgress(positionMs, durationMs, watched, fileId, updatedAt)

    private data class MovieSeed(
        val title: String,
        val year: Int,
        val genre: String,
        val runtimeMin: Int,
        val overview: String?,
        val artId: Long,
        val progressSec: Long? = null,
        val watched: Boolean = false,
        val castNames: List<String> = emptyList(),
    )

    private fun stubbedMovie(id: Long): MovieDetail = movies[id] ?: buildMovie(id)

    private fun buildMovie(id: Long): MovieDetail {
        val seed = movieSeeds[id] ?: movieSeeds.getValue(1L)
        val runtimeMs = seed.runtimeMin * 60_000L
        val art = artFor(seed.artId)
        val sourceJellyfin = "书房 Jellyfin"
        val sourceNas = "客厅 NAS"
        val versions: List<MovieVersion> = when (id) {
            1L -> listOf(
                makeVersion(1, 1, "movies/fog-2160p.mkv", 62.4, 3840, 2160, HdrFormat.DolbyVision,
                    "atmos", 8, runtimeMs / 1000, sourceJellyfin,
                    resumePositionMs = seed.progressSec?.times(1000L)),
                makeVersion(1, 2, "movies/fog-1080p.mkv", 9.8, 1920, 1080, HdrFormat.Sdr,
                    "ac3", 6, runtimeMs / 1000, sourceNas,
                    resumePositionMs = 1_200_000L),
            )
            2L -> listOf(
                makeVersion(2, 1, "movies/red-eye-2160p.mkv", 44.2, 3840, 2160, HdrFormat.DolbyVision,
                    "atmos", 8, runtimeMs / 1000, sourceNas,
                    resumePositionMs = seed.progressSec?.times(1000L)),
            )
            5L -> listOf(
                makeVersion(5, 1, "movies/west-of-salt-1080p.mkv", 6.9, 1920, 1080, HdrFormat.Sdr,
                    "ac3", 6, runtimeMs / 1000, sourceNas,
                    resumePositionMs = seed.progressSec?.times(1000L)),
            )
            6L -> listOf(
                makeVersion(6, 1, "movies/bluebird-gear-1440p.mkv", 18.4, 2560, 1440, HdrFormat.Hlg,
                    "atmos", 8, runtimeMs / 1000, sourceJellyfin, bitrateMbps = 23.6),
            )
            else -> {
                val hdr = if (id % 2 == 0L) HdrFormat.DolbyVision else HdrFormat.Sdr
                val source = if (id % 3 == 0L) sourceNas else sourceJellyfin
                val width = if (hdr == HdrFormat.DolbyVision) 3840 else 1920
                val height = if (hdr == HdrFormat.DolbyVision) 2160 else 1080
                listOf(
                    makeVersion(id, 1, "movies/${id}-${height}p.mkv", if (height == 2160) 46.2 else 8.4,
                        width, height, hdr, if (hdr == HdrFormat.DolbyVision) "atmos" else "ac3",
                        if (hdr == HdrFormat.DolbyVision) 8 else 6, runtimeMs / 1000, source,
                        resumePositionMs = seed.progressSec?.times(1000L)),
                )
            }
        }
        val fileId = versions.firstOrNull()?.file?.id
        val progress = seed.progressSec?.let { sec ->
            val pos = if (seed.watched) runtimeMs else sec * 1000L
            progressFor(fileId, pos, runtimeMs, seed.watched)
        }
        val people = if (seed.castNames.isEmpty()) cast("沈叙", "林岸", "顾遥", "何未", "秦渡") else cast(*seed.castNames.toTypedArray())
        return MovieDetail(
            movie = Movie(
                id = id,
                title = seed.title,
                originalTitle = null,
                sortTitle = seed.title,
                year = seed.year,
                overview = seed.overview,
                runtimeMs = runtimeMs,
                rating = null,
                genres = listOf(seed.genre),
            ),
            versions = versions,
            people = people,
            progress = progress,
            artwork = art,
            audioTracks = versions.firstOrNull()?.audioTracks ?: emptyList(),
            subtitleTracks = versions.firstOrNull()?.subtitleTracks ?: emptyList(),
        )
    }

    private fun stubbedShow(id: Long): ShowDetail = shows[id] ?: buildShow(id)

    private fun buildShow(id: Long): ShowDetail = when (id) {
        10L -> lanternShow()
        12L -> twelveSeasonShow()
        else -> signalShow()
    }

    private fun makeEpisode(
        showId: Long,
        seasonId: Long,
        seasonNumber: Int,
        episodeNumber: Int,
        title: String,
        overview: String?,
        runtimeMs: Long,
        progress: PlaybackProgress?,
        stillKey: String?,
    ): EpisodeWithProgress {
        val epId = seasonId * 1000 + episodeNumber
        val fileId = showId * 100000 + epId % 100000
        val file = LibraryFile(
            id = fileId,
            sourceId = 2,
            locator = "shows/$showId/season-$seasonNumber/episode-%02d.mkv".format(episodeNumber),
            metadata = FileMetadata(
                sizeBytes = (runtimeMs.toDouble() * 1_250_000).toLong(),
                durationMs = runtimeMs,
                width = 3840,
                height = 2160,
                videoCodec = "hevc",
                hdrFormat = HdrFormat.DolbyVision,
                audioCodec = "atmos",
                audioChannels = 8,
            ),
        )
        val linkedProgress = progress?.copy(fileId = progress.fileId ?: fileId)
        return EpisodeWithProgress(
            episode = Episode(
                id = epId,
                showId = showId,
                seasonId = seasonId,
                seasonNumber = seasonNumber,
                episodeNumber = episodeNumber,
                title = title,
                originalTitle = null,
                overview = overview,
                runtimeMs = runtimeMs,
                rating = null,
            ),
            progress = linkedProgress,
            available = true,
            fileId = fileId,
            stillKey = stillKey,
            file = file,
            sourceName = "书房 Jellyfin",
        )
    }

    private fun signalShow(): ShowDetail {
        val titles = listOf("静默", "杂音", "重复", "呼号", "中继", "偏移", "第七个", "回波")
        val overviews = listOf(
            "电台停播十年后，第一段信号准时响起。",
            "录音带里混进了一个不属于值班员的声音。",
            "每段信号都在重复同一组数字，只差一位。",
            "他们查到了呼号的主人，可那个人还没出生。",
            "山顶的中继站里，有人比他们先到。",
            "信号开始提前，每晚早三分钟。",
            "第七段信号来了，里面有明天的天气和一个名字。",
            "有人决定不再回答。",
        )
        val stills = listOf("art_signal", "art_lantern", "art_route", "art_crater", "art_tunnel", "art_well", "art_kite", "art_clock")
        val runtime = 50 * 60_000L
        val season1 = SeasonDetail(
            season = Season(id = 901, showId = 9, seasonNumber = 1),
            episodes = titles.mapIndexed { i, title ->
                val number = i + 1
                val epRuntime = if (i == 3) 50 * 60_000L else (50 + (i * 7) % 5 - 2).toLong() * 60_000L
                val progress = when {
                    i < 3 -> progressFor(null, epRuntime, epRuntime, true, 1_750_000_000L + i)
                    i == 3 -> progressFor(null, (epRuntime * 0.54).toLong(), epRuntime, false, 1_760_000_000L)
                    else -> null
                }
                makeEpisode(9, 901, 1, number, title, overviews[i], epRuntime, progress, stills[i % stills.size])
            },
        )
        val season2Titles = listOf("延迟", "回执", "盲区", "同频", "落点", "回声", "门后", "未寄出")
        val season2 = SeasonDetail(
            season = Season(id = 902, showId = 9, seasonNumber = 2),
            episodes = (1..8).map { number ->
                makeEpisode(
                    9, 902, 2, number, season2Titles[number - 1],
                    "第二季第 $number 集。信号从三天后传来，而回答的人越来越少了。",
                    runtime, null, stills[(number + 3) % stills.size],
                )
            },
        )
        return recomputeNextUp(
            ShowDetail(
                show = Show(
                    id = 9, title = "第七个信号", originalTitle = "THE SEVENTH SIGNAL",
                    sortTitle = "第七个信号", year = 2026,
                    overview = "废弃的无线电台每晚准时响起六段信号。第七段，是从三天后传来的。",
                    genres = listOf("悬疑"),
                ),
                seasons = listOf(season1, season2),
                people = cast("沈叙", "林岸", "顾遥", "何未", "秦渡"),
                artwork = Artwork("art_signal", "art_signal", null),
            ),
        )
    }

    private fun lanternShow(): ShowDetail {
        val titles = listOf("点灯", "渡口", "狐火", "借伞", "石阶", "雾中来客", "归潮", "不归山")
        val overviews = listOf(
            "新来的巡夜人接过一盏不能熄的灯。",
            "末班船载来一位没有影子的客人。",
            "山腰亮起第二盏灯，可巡夜人只有一个。",
            "雨夜里，有人来还三十年前借走的伞。",
            "石阶今晚多了一级。",
            "雾里的脚步声停在了门前。",
            "潮水退得太远，露出了旧村子。",
            "灯灭了一次。",
        )
        val runtime = 24 * 60_000L
        val stills = listOf("art_lantern", "art_fog", "art_sea", "art_ferry", "art_kite", "art_snow", "art_well", "art_camp")
        fun season(number: Int, seasonId: Long): SeasonDetail = SeasonDetail(
            season = Season(id = seasonId, showId = 10, seasonNumber = number),
            episodes = titles.mapIndexed { i, title ->
                val epNumber = i + 1
                val progress = if (number == 1) {
                    when {
                        i < 5 -> progressFor(null, runtime, runtime, true, 1_750_000_000L + i)
                        i == 5 -> progressFor(null, 1_065_600L, runtime, false, 1_760_000_000L)
                        else -> null
                    }
                } else null
                makeEpisode(
                    10, seasonId, number, epNumber, if (number == 1) title else "归途 $epNumber",
                    if (number == 1) overviews[i] else null, runtime, progress,
                    stills[(i + number) % stills.size],
                )
            },
        )
        return recomputeNextUp(
            ShowDetail(
                show = Show(
                    id = 10, title = "山海巡夜人", originalTitle = "NIGHT WARDEN",
                    sortTitle = "山海巡夜人", year = 2025,
                    overview = "山与海的交界处，巡夜人提着一盏不能熄的灯。",
                    genres = listOf("动画"),
                ),
                seasons = listOf(season(1, 1001), season(2, 1002)),
                people = cast("沈叙", "林岸", "顾遥"),
                artwork = Artwork("art_lantern", "art_lantern", "logo_lantern"),
            ),
        )
    }

    private fun twelveSeasonShow(): ShowDetail {
        val runtime = 45 * 60_000L
        val stills = listOf("art_camp", "art_snow", "art_route", "art_fog", "art_clock", "art_garden")
        val seasons = (1..12).map { seasonNumber ->
            val seasonId = 1_000_000L + seasonNumber
            SeasonDetail(
                season = Season(id = seasonId, showId = 12, seasonNumber = seasonNumber),
                episodes = (1..6).map { episodeNumber ->
                    val isCurrent = seasonNumber == 12 && episodeNumber == 2
                    val progress = if (isCurrent) {
                        progressFor(null, runtime / 3, runtime, false, 1_760_000_000L)
                    } else null
                    makeEpisode(
                        12, seasonId, seasonNumber, episodeNumber,
                        "第 $seasonNumber 季 · 第 $episodeNumber 集",
                        "十二个季节，六段回忆。", runtime, progress,
                        stills[(seasonNumber + episodeNumber) % stills.size],
                    )
                },
            )
        }
        return recomputeNextUp(
            ShowDetail(
                show = Show(
                    id = 12, title = "十二季", originalTitle = "TWELVE SEASONS",
                    sortTitle = "十二季", year = 2024,
                    overview = "十二个季节，每一季都在同一个小镇重新开始。",
                    genres = listOf("剧情"),
                ),
                seasons = seasons,
                people = cast("沈叙", "秦渡"),
                artwork = Artwork("art_camp", "art_camp", null),
            ),
        )
    }

    private fun manyEpisodesShow(): ShowDetail {
        val base = signalShow()
        val runtime = 24 * 60_000L
        val stills = listOf("art_signal", "art_lantern", "art_route", "art_crater")
        val episodes = (1..1200).map { epNum ->
            makeEpisode(
                9, 901, 1, epNum, "第 $epNum 夜",
                "一千二百个夜晚，档案室里的灯一盏一盏亮起。", runtime, null,
                stills[epNum % stills.size],
            )
        }
        return recomputeNextUp(
            ShowDetail(
                show = base.show.copy(
                    id = 9, title = "千夜档案馆", originalTitle = "THOUSAND NIGHTS",
                    year = 2026,
                    overview = "一千二百个夜晚，档案室里的灯一盏一盏亮起。",
                ),
                seasons = listOf(
                    SeasonDetail(
                        season = Season(id = 901, showId = 9, seasonNumber = 1),
                        episodes = episodes,
                    ),
                ),
                people = base.people,
                artwork = Artwork("art_signal", "art_signal", null),
            ),
        )
    }

    private val movieSeeds: Map<Long, MovieSeed> = mapOf(
        1L to MovieSeed(
            "雾港", 2025, "悬疑", 118,
            "灯塔熄灭的那一夜，港口没有等回任何一艘船。守塔人的女儿回到岛上，发现航海日志少了一页。她沿着潮水退去后露出的旧栈桥，一间一间敲开还亮着灯的屋子，问的是同一句话：那晚，谁最后看见过灯？",
            1, progressSec = 4360, castNames = listOf("沈叙", "林岸", "顾遥", "何未", "秦渡"),
        ),
        2L to MovieSeed("长夜航线", 2024, "惊悚", 107, "凌晨两点的跨洋航班上，第 41 排多出了一位没有登记的乘客。", 2, progressSec = 2714, castNames = listOf("林岸", "秦渡")),
        3L to MovieSeed("末班渡轮", 2023, "剧情", 126, "停航前的最后一班渡轮，船长答应多等一个人十分钟。", 3, castNames = listOf("顾遥", "何未")),
        4L to MovieSeed("环形山来信", 2026, "科幻", 131, "月球邮局只剩一名邮递员，他收到一封寄给未来的信。", 4, castNames = listOf("沈叙", "顾遥")),
        5L to MovieSeed("盐湖以西", 2022, "公路", 99, "一辆旧车，两个不说话的人，和一片看不到边的盐湖。", 5, progressSec = 1200, castNames = listOf("林岸", "何未")),
        6L to MovieSeed("青鸟与齿轮", 2025, "动画", 104, "会修钟的女孩捡到一只不会飞的机械青鸟，整座城市的时间开始倒着走。", 6, castNames = listOf("沈叙", "秦渡")),
        7L to MovieSeed("十一月的风筝", 2021, "家庭", 112, "父亲离家那年留下的风筝，被孩子在十一月重新放上了天。", 7, castNames = listOf("顾遥", "何未")),
        8L to MovieSeed("失重花园", 2026, "科幻", 115, "轨道温室失去重力控制，最后一位园丁决定不离开。", 8, castNames = listOf("沈叙", "林岸")),
        9L to MovieSeed("第七个信号", 2026, "悬疑", 50, "废弃的无线电台每晚准时响起六段信号。第七段，是从三天后传来的。", 9),
        10L to MovieSeed("山海巡夜人", 2025, "动画", 24, "山与海的交界处，巡夜人提着一盏不能熄的灯。", 10),
        11L to MovieSeed("午夜放映员", 2024, "剧情", 98, "老影院停业前夜，放映员在最后一卷胶片里看见了自己。", 11, castNames = listOf("沈叙", "秦渡")),
        12L to MovieSeed("北纬四十度的雪", 2023, "爱情", 122, "大雪封住了铁路，两个陌生人在小站等同一班车。", 12, castNames = listOf("林岸", "顾遥")),
        13L to MovieSeed("回声井", 2022, "惊悚", 93, "干涸三十年的老井里，每晚都传来同一个孩子的回声。", 13, castNames = listOf("何未", "秦渡")),
        14L to MovieSeed("红隧道", 2024, "动作", 101, "一条还没通车的隧道，一场不能停下来的追逐。", 14, castNames = listOf("沈叙", "林岸")),
        15L to MovieSeed("三分之一的海", 2023, "剧情", 109, "三姐弟继承了一片海，却只分到各自的三分之一。", 15, castNames = listOf("顾遥", "何未")),
        16L to MovieSeed("纸上的鲸", 2025, "动画", 91, "美术教室的一张蓝纸，被折成了一头想回海里的鲸。", 16, castNames = listOf("林岸", "秦渡")),
        17L to MovieSeed("最后一个夏令营", 2021, "喜剧", 96, "营地明天就要拆了，今晚谁也不肯先睡。", 17, castNames = listOf("林岸", "秦渡")),
        18L to MovieSeed("钟楼十三响", 2022, "悬疑", 117, "小镇的钟楼在半夜敲了十三下，第二天少了一个人。", 18, watched = true, progressSec = 117 * 60, castNames = listOf("沈叙", "顾遥")),
    )
}
