import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

extension CoreSuite {
    @Suite struct Opening {
        @Test(.timeLimit(.minutes(2))) func opensEmptyClosesAndOpensAgain() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            for _ in 0..<2 {
                let (host, services) = try await openHost(sandbox)
                #expect(try await moviePage(services.library).isEmpty)
                #expect(FileManager.default.fileExists(atPath: sandbox.settings.databaseURL.path))
                host.shutdown()
                guard case .failed(.closed) = host.state else {
                    Issue.record("state after shutdown: \(host.state)")
                    return
                }
            }
        }

        @Test(.timeLimit(.minutes(2))) func unusableFolderFailsThenRetrySucceeds() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            // A file where the data folder should be.
            try Data().write(to: sandbox.settings.dataDirectory)
            let host = makeHost(sandbox)
            defer { host.shutdown() }
            host.start()
            #expect(await host.services() == nil)
            expectStorageFailure(host)

            try FileManager.default.removeItem(at: sandbox.settings.dataDirectory)
            host.retry()
            #expect(await host.services() != nil)
        }

        @Test(.timeLimit(.minutes(2))) func damagedDatabaseFailsThenRetrySucceeds() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            try sandbox.folder("data")
            try Data(String(repeating: "not a database ", count: 200).utf8)
                .write(to: sandbox.settings.databaseURL)
            let host = makeHost(sandbox)
            defer { host.shutdown() }
            host.start()
            #expect(await host.services() == nil)
            expectStorageFailure(host)
            // Nothing waits for a core that is not coming.
            #expect(host.library(waitingUpTo: 30) == nil)

            try FileManager.default.removeItem(at: sandbox.settings.databaseURL)
            host.retry()
            #expect(await host.services() != nil)
            #expect(host.library(waitingUpTo: 0) != nil)
        }

        @Test(.enabled(if: getuid() != 0, "root may write anywhere"), .timeLimit(.minutes(2)))
        func readOnlyFolderFails() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let data = try sandbox.folder("data")
            try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: data.path)
            defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: data.path) }
            let host = makeHost(sandbox)
            defer { host.shutdown() }
            host.start()
            #expect(await host.services() == nil)
            expectStorageFailure(host)
        }

        @Test(.timeLimit(.minutes(2))) func shutdownWhileOpeningLeavesNothingWaiting() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let host = makeHost(sandbox)
            let changes = Recorder(host.events.libraryChanges())
            host.start()
            let waiting = Task { await host.services() }
            host.shutdown()
            #expect(await waiting.value == nil)
            #expect(host.library(waitingUpTo: 30) == nil)
            try await eventually("stream end") { changes.ended }
            host.start()
            #expect(await host.services() == nil)
        }

        @Test func onlyOrdinaryLaunchesOpenTheCore() {
            #expect(CoreLaunch.opensCore(arguments: ["Velox"], environment: [:]))
            #expect(CoreLaunch.opensCore(arguments: ["Velox", "-memorySecrets"], environment: [:]))
            #expect(CoreLaunch.opensCore(
                arguments: ["Velox", "-veloxKeepControls", "-uiPrefs", "x", "-uiKeepPrefs"], environment: [:]
            ))
            for argument in ["-uiCase", "-uiPage", "-snapshot", "-veloxSelfTest", "-veloxQuitTest", "-playFile"] {
                #expect(!CoreLaunch.opensCore(arguments: ["Velox", argument, "x"], environment: [:]))
            }
            #expect(!CoreLaunch.opensCore(
                arguments: ["Velox"], environment: ["XCTestConfigurationFilePath": "/x"]
            ))
        }

        @Test func metadataLanguageFollowsTheInterface() {
            #expect(CoreSettings.metadataLanguage(for: "zh-Hans") == "zh-CN")
            #expect(CoreSettings.metadataLanguage(for: "zh-Hant") == "zh-TW")
            #expect(CoreSettings.metadataLanguage(for: "en") == "en-US")
            #expect(CoreSettings.metadataLanguage(for: "ja") == "ja")
        }

        private func expectStorageFailure(_ host: CoreHost) {
            guard case .failed(.storage) = host.state else {
                Issue.record("state: \(host.state)")
                return
            }
        }
    }
}
