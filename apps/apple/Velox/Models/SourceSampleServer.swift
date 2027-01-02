// Debug-only sample of a media server. Paths are made of ids, as real ones are,
// so a screen that takes a name from a path shows it at once. Names are made up.
#if DEBUG
import Foundation

nonisolated enum SampleServer {
    static let movies = "f3c1a9"
    static let shows = "7be204"
    static let animation = "c90d5e"
    static let series = shows + "/4d81f0"
    static let season = series + "/a2c7e9"

    static let suggestions = FolderSuggestions(items: [
        SuggestedFolder(path: movies, name: "电影", kind: .movie, selected: true, videoCount: 126),
        SuggestedFolder(path: shows, name: "剧集", kind: .show, selected: true, subfolderCount: 38),
        SuggestedFolder(path: animation, name: "动画", kind: .show, selected: true, subfolderCount: 9),
        SuggestedFolder(path: "1aa0b7", name: "家庭视频", kind: .auto, countsKnown: false),
        SuggestedFolder(path: "2bb1c8", name: "音乐", locked: true, countsKnown: false),
        SuggestedFolder(path: "3cc2d9", name: "照片", locked: true, countsKnown: false),
        SuggestedFolder(path: "4dd3ea", name: "图书", locked: true, countsKnown: false),
        SuggestedFolder(path: "5ee4fb", name: "直播", locked: true, countsKnown: false),
    ])

    static let nothingPlayable = FolderSuggestions(items: suggestions.items.filter(\.locked))

    static func entries(_ folder: FolderRef) -> [FolderEntry]? {
        func dir(_ id: String, _ name: String) -> FolderEntry {
            FolderEntry(name: name, path: folder.appending(id).path, isFolder: true,
                        modifiedAtEpochSec: SampleSourcesClient.epoch("2026-12-22"))
        }
        func video(
            _ file: String, _ name: String, _ art: String, _ gigabytes: Double, minutes: UInt64,
            progress: Double = 0, seen: Bool = false
        ) -> FolderEntry {
            var entry = FolderEntry(
                name: name, path: folder.appending(file).path, isFolder: false, category: .video,
                sizeBytes: UInt64(gigabytes * 1e9), modifiedAtEpochSec: SampleSourcesClient.epoch("2026-12-20"))
            entry.durationMs = minutes * 60_000
            entry.watched = seen
            entry.thumbnail = .asset(name: art)
            if progress > 0 {
                let duration = minutes * 60_000
                entry.progress = PlayState(
                    fileId: 1, positionMs: UInt64(Double(duration) * progress), durationMs: duration, watched: false)
            }
            return entry
        }
        switch folder.path {
        case "":
            return [dir(movies, "电影"), dir(shows, "剧集"), dir(animation, "动画")]
        case movies:
            var disc = video("9d0e11.v1.disc.m2ts", "末班渡轮 (2024)", "art_ferry", 42.1, minutes: 127)
            disc.isDisc = true
            return [
                video("8a11c2.v1.mkv", "雾港 (2025).mkv", "art_fog", 62.4, minutes: 119, progress: 0.61),
                video("5b22d3.v1.mkv", "长夜航线 (2025) - 1080p.mkv", "art_route", 11.2, minutes: 108),
                video("5b22d3.v2.mkv", "长夜航线 (2025) - 4K.mkv", "art_route", 48.6, minutes: 108),
                disc,
                video("6c33e4.v1.mkv", "环形山来信 (2026).mkv", "art_crater", 58.1, minutes: 131, seen: true),
            ]
        case shows:
            return [dir("4d81f0", "第七个信号"), dir("b5e2a1", "北岸档案")]
        case animation:
            return [dir("d46f70", "山海巡夜人")]
        case series:
            return [dir("a2c7e9", "第 1 季"), dir("e8b305", "第 2 季")]
        case season:
            return (1...6).map { episode in
                video(
                    "0f\(episode)9ab.v1.mkv", "S01E0\(episode) - 第 \(episode) 次呼叫.mkv", "art_signal",
                    5.1 + Double(episode % 3) * 0.4, minutes: 50, progress: episode == 4 ? 0.54 : 0,
                    seen: episode < 4)
            }
        default:
            return nil
        }
    }
}
#endif
