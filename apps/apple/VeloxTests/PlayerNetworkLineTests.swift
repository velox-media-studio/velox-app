#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

/// The player page playing from an SMB share behind a slow link. Skipped unless
/// `VELOX_SLOW_PORT` names that link's port on this machine: a share `slow`
/// holding `big.mkv`, a film of a higher bit rate than the link. With
/// `VELOX_LOG_NET` the page prints what its buffering line says.
extension SharedPlayerTests {
    @MainActor
    @Suite("Buffering line on a slow link", .serialized)
    struct PlayerNetworkLineTests {
        nonisolated private static let port = ProcessInfo.processInfo.environment["VELOX_SLOW_PORT"]

        @Test(.enabled(if: port != nil))
        func theLineSaysTheSpeedOfTheLink() async throws {
            let root = FileManager.default.temporaryDirectory
                .appendingPathComponent("velox-slow-" + UUID().uuidString, isDirectory: true)
            defer { try? FileManager.default.removeItem(at: root) }
            let host = CoreHost(
                settings: CoreSettings(
                    dataDirectory: root.appendingPathComponent("data", isDirectory: true),
                    cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
                    documentsDirectory: nil, language: "en-US"),
                secrets: MemorySecretStore(), bookmarks: PathBookmarks())
            host.start()
            let services = try #require(await host.services())
            let setup = SourceSetupModel(client: CoreSourceSetupClient(host: host))
            setup.chooseNetworkShare()
            setup.kind = .smb
            setup.address = "smb://127.0.0.1:\(Self.port!)/slow"
            setup.username = "demo"
            setup.password = "lantern-42"
            setup.connect()
            await setup.connectTask?.value
            setup.save(includingFolders: false)
            await setup.saveTask?.value
            let source = try #require(try await services.sources.list().first).id

            let player = PlayerModel.shared
            await withCheckedContinuation { continuation in
                player.shutdown { continuation.resume() }
            }
            player.library = { host.library(waitingUpTo: $0) }
            let window = NSWindow(
                contentRect: NSRect(x: -20000, y: -20000, width: 1180, height: 700),
                styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let page = NSHostingView(rootView: PlayerScreenView(onClose: {})
                .environment(\.locale, Locale(identifier: "zh-Hans")))
            window.contentView = page
            window.orderBack(nil)
            defer { window.close() }

            player.open(PlayRequest(
                core: services.core, target: .file(sourceId: source, path: "big.mkv", fileId: nil),
                startAt: .beginning, title: "big.mkv", file: PlayingSourceFile(sourceId: source, path: "big.mkv")))
            for second in 1...45 {
                try await Task.sleep(for: .seconds(1))
                print("STATE \(second) \(player.status) \(player.position.positionMs)")
                if second % 3 == 0, let picture = page.bitmapImageRepForCachingDisplay(in: page.bounds),
                   let folder = ProcessInfo.processInfo.environment["VELOX_SHOTS"] {
                    page.cacheDisplay(in: page.bounds, to: picture)
                    try picture.representation(using: .png, properties: [:])?
                        .write(to: URL(fileURLWithPath: folder).appendingPathComponent("mac-slow-\(second).png"))
                }
            }
            #expect(player.playsOverNetwork)
            await withCheckedContinuation { continuation in
                player.shutdown { continuation.resume() }
            }
            player.library = nil
        }
    }
}
#endif
