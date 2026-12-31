#if DEBUG
import Foundation

/// The search of the design prototype, for previews and screenshots. It
/// answers the fog character and its spelling; `nores` finds nothing and
/// `searchfail` fails.
nonisolated struct SampleSearchClient: SearchClient {
    var caseName = "default"

    @MainActor func search(_ query: SearchQuery) async throws -> SearchResults {
        if caseName == "search-failed" { throw LibraryError.unavailable }
        let text = query.text.lowercased()
        guard caseName != "search-nores", ["雾", "wu", "fog"].contains(where: text.contains) else {
            return SearchResults()
        }
        var results = Self.fog
        if query.scope != nil {
            results.here = SearchGroup(items: [Self.file("影音/电影/雾港 (2025) 花絮", folder: true)])
        }
        if caseName == "search-offline" {
            results.best?.available = false
            results.episodes.items[0].available = false
            results.files.items[0].available = false
        }
        if caseName == "search-more" || caseName == "search-group" {
            results.episodes.hasMore = true
            if query.limit > SearchModel.groupLimit {
                results.episodes.items = (1...SearchModel.moreLimit).map { Self.episode(UInt32($0)) }
            }
        }
        return results
    }

    /// Puts the page in the state a screenshot or preview names.
    @MainActor static func stage(_ model: SearchModel, caseName: String) {
        switch caseName {
        case "search-recent":
            for word in ["末班渡轮", "wugang", "雾港"] {
                model.text = word
                model.record()
            }
            model.text = ""
        case "search-results", "search-offline", "search-more", "search-failed":
            model.text = "雾"
        case "search-here":
            model.enter(scope: SearchScope(sourceId: SampleSourcesClient.nasID, folder: "影音/电影"), name: "电影")
            model.text = "雾"
        case "search-nores":
            model.text = "量子面条"
        case "search-person":
            model.text = "雾"
            model.path = [.person(person)]
        case "search-group":
            model.text = "雾"
            model.path = [.group(.episodes)]
        default:
            break
        }
    }

    func personWorks(id: UInt64) async throws -> [SearchMedia] {
        [Self.media(1, "fog", "雾港", 2025, "悬疑"), Self.media(3, "ferry", "末班渡轮", 2023, "剧情")]
    }

    static let person = SearchPerson(id: 1, name: "雾岛 遥", avatar: nil, workCount: 2)

    private static var fog: SearchResults {
        var best = media(1, "fog", "雾港", 2025, "悬疑")
        best.progress = PlaybackProgress(positionMs: 4_360_000, durationMs: 7_100_000, watched: false)
        var cast = media(3, "ferry", "末班渡轮", 2023, "剧情")
        cast.matchedPerson = person.name
        var results = SearchResults()
        results.best = best
        results.media = SearchGroup(items: [cast])
        results.episodes = SearchGroup(items: [
            SearchEpisode(
                id: 102_006, showId: 102, showTitle: "山海巡夜人", seasonNumber: 1, episodeNumber: 6,
                title: "雾中来客", still: .asset("art_lantern"), fileId: 601_006, progress: nil,
                watched: true, available: true),
            SearchEpisode(
                id: 101_103, showId: 101, showTitle: "第七个信号", seasonNumber: 2, episodeNumber: 3,
                title: "大雾预警", still: .asset("art_signal"), fileId: 501_203, progress: nil,
                watched: false, available: true),
        ])
        results.files = SearchGroup(items: [
            file("影音/电影/雾港 (2025) 花絮", folder: true),
            file("影音/电影/雾港 (2025) 花絮/雾港.2025.花絮.1.拍摄现场.1080p.mkv", folder: false),
        ])
        results.people = SearchGroup(items: [person])
        return results
    }

    private static func media(
        _ id: UInt64, _ key: String, _ title: String, _ year: UInt16, _ genre: String
    ) -> SearchMedia {
        SearchMedia(
            mediaType: .movie, mediaId: id, title: title, originalTitle: nil, year: year,
            genres: [genre], poster: .asset("art_\(key)"), progress: nil, nextUp: nil,
            watched: false, available: true, matchedPerson: nil)
    }

    private static func episode(_ number: UInt32) -> SearchEpisode {
        SearchEpisode(
            id: 102_000 + UInt64(number), showId: 102, showTitle: "山海巡夜人", seasonNumber: 1,
            episodeNumber: number, title: "雾夜 \(number)", still: nil,
            fileId: 601_000 + UInt64(number), progress: nil, watched: false, available: true)
    }

    private static func file(_ path: String, folder: Bool) -> SearchFile {
        SearchFile(
            sourceId: SampleSourcesClient.nasID, sourceName: "客厅 NAS", path: path, fileId: nil,
            isDirectory: folder, sizeBytes: folder ? 0 : 1_200_000_000,
            owner: folder ? nil : .movie(id: 1, title: "雾港"), available: true)
    }
}
#endif
