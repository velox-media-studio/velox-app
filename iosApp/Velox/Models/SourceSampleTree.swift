// Debug-only sample folder contents. All names and titles are made up.
#if DEBUG
import Foundation

nonisolated enum SampleTree {
    private typealias Art = (art: String, title: String, seconds: UInt64, movie: UInt64?)

    private static let art: [String: Art] = [
        "fog": ("art_fog", "雾港", 7122, 1), "route": ("art_route", "长夜航线", 6462, 2),
        "ferry": ("art_ferry", "末班渡轮", 7602, 3), "crater": ("art_crater", "环形山来信", 7902, 4),
        "salt": ("art_salt", "盐湖以西", 5982, 5), "gear": ("art_gear", "青鸟与齿轮", 6282, 6),
        "kite": ("art_kite", "十一月的风筝", 6762, 7), "garden": ("art_garden", "失重花园", 6942, 8),
        "booth": ("art_booth", "午夜放映员", 5922, 9), "snow": ("art_snow", "北纬四十度的雪", 7362, nil),
        "well": ("art_well", "回声井", 5622, nil), "tunnel": ("art_tunnel", "红隧道", 6102, nil),
        "sea": ("art_sea", "三分之一的海", 6582, nil), "whale": ("art_whale", "纸上的鲸", 5502, nil),
        "camp": ("art_camp", "最后一个夏令营", 5802, nil), "clock": ("art_clock", "钟楼十三响", 7062, nil),
        "signal": ("art_signal", "第七个信号", 3042, nil), "lantern": ("art_lantern", "山海巡夜人", 1482, nil),
    ]

    /// Name prefixes of the files that have subtitles.
    static let subtitled = [
        "Fog.Harbor.2025.2160p", "Red.Eye", "Last.Ferry", "Letters.From.The.Crater.2026.2160p",
        "Bluebird", "Snow.At", "Red.Tunnel", "Thirteen", "The.Seventh", "[字幕组]",
    ]

    /// Folders whose counts are stated rather than built: folders, videos,
    /// photos, other files.
    static let counts: [String: (UInt64, UInt64, UInt64, UInt64)] = [
        "1/": (0, 12, 0, 0), "2/": (0, 5, 0, 0), "3/": (0, 3, 0, 0),
        "10/影音": (5, 0, 0, 0), "10/照片": (0, 0, 24, 0), "10/待整理": (0, 0, 0, 3),
        "10/影音/电影": (96, 12, 0, 0), "10/影音/剧集": (31, 0, 0, 0), "10/影音/动画": (14, 0, 0, 0),
        "10/影音/家庭录像": (0, 2000, 0, 0), "10/影音/音乐": (220, 0, 0, 0),
        "10/影音/电影/雾港 (2025) 花絮": (0, 4, 0, 0), "10/影音/电影/导演讲解": (0, 6, 0, 0),
        "10/影音/剧集/第七个信号": (2, 0, 0, 0), "10/影音/剧集/北岸档案": (3, 0, 0, 0),
        "10/影音/剧集/旧城夜话": (1, 0, 0, 0),
        "10/影音/剧集/第七个信号/第 1 季": (0, 8, 0, 0), "10/影音/剧集/第七个信号/第 2 季": (0, 8, 0, 0),
        "10/影音/剧集/第七个信号/第 10 季 预告": (0, 1, 0, 0),
        "10/影音/动画/山海巡夜人": (0, 13, 0, 0), "10/影音/动画/青鸟与齿轮 特典": (0, 3, 0, 0),
        "10/影音/动画/纸上的鲸 (2025)": (0, 1, 0, 0),
        "12/旧片": (0, 22, 0, 0), "12/纪录片": (0, 9, 0, 0),
    ]

    private static func join(_ folder: FolderRef, _ name: String) -> String {
        folder.appending(name).path
    }

    private static func dir(_ folder: FolderRef, _ name: String, _ day: String = "2026-11-02") -> FolderEntry {
        FolderEntry(
            name: name, path: join(folder, name), isFolder: true,
            modifiedAtEpochSec: SampleSourcesClient.epoch(day)
        )
    }

    private static func other(
        _ folder: FolderRef, _ name: String, _ gigabytes: Double, category: FileCategory = .other,
        day: String = "2026-12-20"
    ) -> FolderEntry {
        FolderEntry(
            name: name, path: join(folder, name), isFolder: false, category: category,
            sizeBytes: UInt64(gigabytes * 1e9), modifiedAtEpochSec: SampleSourcesClient.epoch(day)
        )
    }

    /// `raw` files were not recognised, so they have no title.
    private static func video(
        _ folder: FolderRef, _ name: String, _ id: String, _ gigabytes: Double, _ day: String,
        raw: Bool = false, seconds: UInt64? = nil, progress: Double = 0, seen: Bool = false,
        focus: Double? = nil, title: String? = nil
    ) -> FolderEntry {
        let info = art[id]!
        let durationMs = (seconds ?? info.seconds) * 1000
        var entry = other(folder, name, gigabytes, category: .video, day: day)
        entry.durationMs = durationMs
        entry.watched = seen
        entry.title = raw ? nil : (title ?? info.title)
        entry.badges = SampleQuality.badges(fileName: name)
        entry.movieId = raw ? nil : info.movie
        entry.thumbnail = focus.map { .asset(name: info.art, focusX: $0, zoom: 1.9) } ?? .asset(name: info.art)
        if progress > 0 {
            entry.progress = PlayState(
                fileId: 0, positionMs: UInt64(progress * Double(durationMs / 1000)) * 1000,
                durationMs: durationMs, watched: false
            )
        }
        return entry
    }

    private static func movies(_ folder: FolderRef) -> [FolderEntry] {
        func movie(
            _ name: String, _ id: String, _ gigabytes: Double, _ day: String, progress: Double = 0, seen: Bool = false
        ) -> FolderEntry {
            video(folder, name + ".mkv", id, gigabytes, day, progress: progress, seen: seen)
        }
        return [
            movie("Fog.Harbor.2025.2160p.BluRay.REMUX.DV.TrueHD.7.1", "fog", 62.4, "2026-12-20", progress: 0.61),
            movie("Red.Eye.2024.2160p.WEB-DL.HDR.DDP5.1.Atmos.H.265", "route", 28.7, "2026-12-11", progress: 0.42),
            movie("Last.Ferry.2023.1080p.BluRay.x264.DTS-HD.MA.5.1", "ferry", 11.2, "2026-10-03"),
            movie("Letters.From.The.Crater.2026.2160p.WEB-DL.DV.DDP5.1.Atmos", "crater", 33.9, "2026-12-24"),
            movie("West.Of.Salt.2022.1080p.BluRay.x265.FLAC.2.0", "salt", 9.8, "2025-06-18"),
            movie("Bluebird.And.Gear.2025.1080p.BluRay.REMUX.AVC.TrueHD.5.1", "gear", 14.6, "2026-12-22"),
            movie("Midnight.Projection.2024.2160p.WEB-DL.HDR.AAC.2.0", "booth", 19.4, "2026-09-15", progress: 0.18),
            movie("Snow.At.Forty.North.2023.1080p.BluRay.x264.AC3", "snow", 10.1, "2025-02-09", seen: true),
            movie("Echo.Well.2022.1080p.WEB-DL.H.264.AAC", "well", 8.6, "2025-04-21"),
            movie("Red.Tunnel.2024.2160p.BluRay.REMUX.HDR.DTS-HD.MA.7.1", "tunnel", 41.3, "2026-12-18"),
            movie("A.Third.Of.The.Sea.2023.1080p.BluRay.x264.DTS", "sea", 9.2, "2025-11-30", seen: true),
            movie("Thirteen.2022.1080p.BluRay.x265.10bit.TrueHD.5.1", "clock", 12.8, "2026-08-07"),
        ]
    }

    /// Two thousand camera files.
    private static func camera(_ folder: FolderRef) -> [FolderEntry] {
        let start = Double(SampleSourcesClient.epoch("2008-02-03") - 12 * 3600)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let ids = ["camp", "kite", "sea", "salt", "whale", "garden"]
        return (1...2000).map { i in
            let time = start + Double(i - 1) * 81.2 * 3600 + Double((i * 7919) % 600) * 60
            let c = calendar.dateComponents(
                [.year, .month, .day, .hour, .minute, .second], from: Date(timeIntervalSince1970: time)
            )
            let name = String(
                format: "VID_%04d%02d%02d_%02d%02d%02d.%@", c.year!, c.month!, c.day!, c.hour!, c.minute!, c.second!,
                i % 9 == 0 ? "mov" : "mp4"
            )
            var entry = video(
                folder, name, ids[i % 6], 0.05 + Double((i * 37) % 90) / 70, "2026-01-01", raw: true,
                seconds: UInt64(20 + (i * 53) % 700), seen: i % 7 == 0, focus: Double((i * 31) % 100) / 100
            )
            entry.modifiedAtEpochSec = Int64(time)
            return entry
        }
    }

    static func entries(_ folder: FolderRef) -> [FolderEntry]? {
        func dirs(_ names: [String], _ day: String = "2026-12-21") -> [FolderEntry] {
            names.map { dir(folder, $0, day) }
        }
        func episodes(_ count: Int, _ make: (Int, String) -> FolderEntry) -> [FolderEntry] {
            (1...count).map { make($0, String(format: "%02d", $0)) }
        }
        let source = folder.sourceId
        switch (source, folder.path) {
        case (SampleSourcesClient.downloadsID, ""):
            var audio = video(folder, "潮汐录音 03.flac", "sea", 0.21, "2026-12-20", raw: true, seconds: 1810)
            audio.thumbnail = nil
            return [
                video(folder, "海雾观测 1.mp4", "sea", 0.8, "2026-12-25", raw: true, seconds: 1312),
                video(folder, "海雾观测 2.mp4", "sea", 0.9, "2026-12-25", raw: true, seconds: 1290, focus: 0.6),
                video(folder, "海雾观测 10.mp4", "sea", 0.7, "2026-12-27", raw: true, seconds: 1275, focus: 0.2),
                video(folder, "Letters.From.The.Crater.2026.1080p.WEB-DL.H.264.mkv", "crater", 6.1, "2026-12-26"),
                audio,
                other(folder, "说明.txt", 0.001),
                other(folder, "字体包.zip", 0.034),
            ]
        case (SampleSourcesClient.videosID, ""), (SampleSourcesClient.recordingsID, ""):
            return ["kite", "camp", "whale"].enumerated().map { i, id in
                video(
                    folder, "\(art[id]!.title).1080p.WEB-DL.H.264.AAC.mkv", id, 4.2 + Double(i) * 1.7,
                    "2026-06-1\(i)"
                )
            }
        case (SampleSourcesClient.appFolderID, ""):
            return []
        case (SampleSourcesClient.nasID, ""):
            return [
                dir(folder, "影音", "2026-12-24"), dir(folder, "照片", "2026-12-28"),
                dir(folder, "备份", "2026-12-01"), dir(folder, "待整理", "2026-12-03"),
            ]
        case (SampleSourcesClient.nasID, "影音"):
            return [
                dir(folder, "电影", "2026-12-24"), dir(folder, "剧集", "2026-12-21"),
                dir(folder, "动画", "2026-12-22"), dir(folder, "家庭录像", "2026-10-06"),
                dir(folder, "音乐", "2026-07-14"),
            ]
        case (SampleSourcesClient.nasID, "影音/电影"):
            return [dir(folder, "雾港 (2025) 花絮", "2026-12-20"), dir(folder, "导演讲解", "2026-10-11")]
                + movies(folder)
                + [
                    video(folder, "测试片段_4K60_HDR.mkv", "garden", 1.7, "2026-05-30", raw: true, seconds: 94),
                    other(folder, "poster.jpg", 0.002, category: .photo),
                    other(folder, "movie.nfo", 0.001),
                    other(folder, "Fog.Harbor.2025.sample.par2", 0.05),
                ]
        case (SampleSourcesClient.nasID, "影音/电影/雾港 (2025) 花絮"):
            return ["拍摄现场", "灯塔搭建", "删减片段", "导演访谈"].enumerated().map { i, name in
                video(
                    folder, "雾港.2025.花絮.\(i + 1).\(name).1080p.mkv", "fog", 1.2 + Double(i) * 0.4, "2026-12-20",
                    raw: true, seconds: UInt64(640 + i * 233), focus: Double(i * 30) / 100
                )
            }
        case (SampleSourcesClient.nasID, "影音/剧集"):
            return dirs(["第七个信号", "北岸档案", "旧城夜话"])
        case (SampleSourcesClient.nasID, "影音/剧集/第七个信号"):
            return dirs(["第 1 季", "第 2 季", "第 10 季 预告"])
        case (SampleSourcesClient.nasID, "影音/剧集/第七个信号/第 1 季"):
            return episodes(8) { i, z in
                video(
                    folder, "The.Seventh.Signal.S01E\(z).2160p.WEB-DL.DV.DDP5.1.Atmos.H.265.mkv", "signal",
                    7.2 + Double(i * 3 % 5) * 0.4, "2026-12-21", progress: i == 5 ? 0.54 : 0, seen: i < 5,
                    focus: Double(min(100, (i - 1) * 12)) / 100, title: "第七个信号 第 \(i) 集"
                )
            }
        case (SampleSourcesClient.nasID, "影音/动画"):
            return dirs(["山海巡夜人", "青鸟与齿轮 特典", "纸上的鲸 (2025)"], "2026-12-22")
        case (SampleSourcesClient.nasID, "影音/动画/山海巡夜人"):
            return episodes(13) { i, z in
                video(
                    folder, "[字幕组] 山海巡夜人 - \(z) [1080p][HEVC 10bit][简繁内封].mkv", "lantern",
                    1.1 + Double(i * 7 % 4) * 0.1, String(format: "2026-12-%02d", 9 + i),
                    progress: i == 6 ? 0.74 : 0, seen: i < 6, focus: Double(min(100, i * 8)) / 100,
                    title: "山海巡夜人 第 \(i) 集"
                )
            }
        case (SampleSourcesClient.nasID, "影音/家庭录像"):
            return camera(folder)
        case (SampleSourcesClient.nasID, "照片"):
            return episodes(24) { i, z in
                other(folder, "IMG_20\(z).jpg", 0.004 + Double(i) * 0.0002, category: .photo)
            }
        case (SampleSourcesClient.nasID, "待整理"):
            return [other(folder, "旧硬盘清单.xlsx", 0.002), other(folder, "封面.psd", 0.21), other(folder, "字体.zip", 0.09)]
        case (SampleSourcesClient.jellyfinID, ""):
            return dirs(["电影", "剧集", "动画"])
        case (SampleSourcesClient.webdavID, ""):
            return [dir(folder, "旧片", "2025-12-02"), dir(folder, "纪录片", "2025-08-14")]
                + Array(movies(folder)[6..<12])
        default:
            // Folders that exist in their parent but have no listed content.
            guard let parent = folder.parent, let siblings = entries(parent),
                  siblings.contains(where: { $0.isFolder && $0.name == folder.name })
            else { return source >= 100 && folder.isRoot ? [] : nil }
            return ["kite", "camp", "whale"].enumerated().map { i, id in
                video(
                    folder, "\(art[id]!.title).1080p.WEB-DL.H.264.AAC.mkv", id, 4.2 + Double(i) * 1.7,
                    "2026-06-1\(i)"
                )
            }
        }
    }
}
#endif
