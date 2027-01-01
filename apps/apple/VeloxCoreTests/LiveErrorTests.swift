// What the screens are told when something is wrong, and that leaving stops
// the work.
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private let english = SourceSetupStrings(locale: Locale(identifier: "en"))

/// Prints the words a problem reads as, and checks they hold no password.
private func report(_ backend: Backend, _ what: String, _ problem: SetupProblem?, password: String) {
    guard let problem else {
        Issue.record("\(what): no problem reported")
        return
    }
    let words = english.message(problem)
    print("COPY \(backend.rawValue) \(what): \(words)")
    #expect(!words.isEmpty)
    #expect(!words.contains(password))
    #expect(!String(describing: problem).contains(password))
}

extension CoreSuite {
    @Suite struct LiveErrors {
        @Test(.timeLimit(.minutes(3)), arguments: Backend.remote)
        func wrongPasswordAndWrongKindOfServer(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            let secret = "not-the-password-" + fixture.name

            let wrong = fixture.form(address: fixture.address(), password: secret)
            try await fixture.connect(wrong)
            #expect(wrong.problem == .wrongPassword, "\(String(describing: wrong.problem))")
            report(backend, "wrong password", wrong.problem, password: secret)
            let draft = SourceDraft(kind: .smb, address: "a", password: secret)
            #expect(!"\(draft) \(String(reflecting: draft))".contains(secret))
            wrong.discard()

            // An SMB address that leads to a web server, and the other way.
            let other = try Relay(to: Backend.port(backend == .smb ? "VELOX_LIVE_DAV_PORT" : "VELOX_LIVE_SMB_PORT"))
            defer { other.stop() }
            let address = backend == .smb
                ? "smb://127.0.0.1:\(other.port)/media"
                : "\(backend == .webdavTLS ? "https" : "http")://127.0.0.1:\(other.port)/"
            let mistaken = fixture.form(address: address)
            try await fixture.connect(mistaken)
            report(backend, "wrong kind of server", mistaken.problem, password: livePassword)
            #expect(mistaken.page == .form)
            mistaken.discard()

            let malformed = fixture.form(address: "ftp://[")
            try await fixture.connect(malformed)
            report(backend, "bad address", malformed.problem, password: livePassword)
            malformed.discard()
        }

        @Test(
            .enabled(if: getuid() != 0, "root may read anything"),
            .timeLimit(.minutes(2)), arguments: Backend.all)
        func forbiddenFolderSaysSo(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            let locked = try fixture.folder("locked")
            try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.path)
            defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.path) }
            let source = try await fixture.add()
            let model = try await fixture.page(FolderRef(sourceId: source.id, path: "locked"))
            guard case .failed(.permissionDenied) = model.phase else {
                Issue.record("\(backend): \(model.phase)")
                return
            }
        }

        @Test(.timeLimit(.minutes(2)), arguments: Backend.remote)
        func addingTheSameSourceTwiceIsRefused(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            let source = try await fixture.add()
            let again = fixture.form(address: fixture.address())
            try await fixture.connect(again)
            #expect(again.problem == .alreadyAdded(sourceId: source.id), "\(String(describing: again.problem))")
            report(backend, "already added", again.problem, password: livePassword)
            again.showExisting()
            #expect(again.outcome == .showExisting(source.id))
        }

        @Test(.timeLimit(.minutes(3)), arguments: Backend.servedTLS)
        func certificateIsAskedForAndAChangeIsNoticed(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(2, in: "clips")
            let model = fixture.form(address: fixture.address())
            model.connect()
            await model.connectTask?.value
            let prompt = try #require(model.certificatePrompt, "\(String(describing: model.problem))")
            #expect(prompt.certificate.sha256.count >= 64)
            model.trustCertificate()
            await model.connectTask?.value
            try #require(model.page == .folders, "\(String(describing: model.problem))")
            let source = try await fixture.save(model, includingFolders: false)
            let folder = FolderRef(sourceId: source.id, path: "clips")
            let page = try await fixture.page(folder)
            #expect(page.entries.count == 2)

            fixture.relay?.retarget(try Backend.port("VELOX_LIVE_DAVS_OTHER_PORT"))
            page.load(order: FolderOrder(), showAll: false)
            try await eventually("changed certificate", within: 60) { !page.isReading }
            var presented: Certificate?
            do {
                try await fixture.client.reconnect(source: source.id)
                Issue.record("a changed certificate was accepted")
            } catch SourceError.certificateChanged(let expected, let new) {
                #expect(expected.count == 1)
                #expect(new.sha256 != prompt.certificate.sha256)
                presented = new
            }
            print("COPY \(backend.rawValue) certificate changed: folder \(page.phase) problem \(String(describing: page.problem))")
            let replacement = try #require(presented)
            let refused = FolderPhase.failed(.certificateChanged(
                expected: [prompt.certificate.sha256], presented: replacement))
            #expect(page.phase == refused || page.problem == .certificateChanged)

            try await fixture.setup.trustCertificate(source: source.id, sha256: replacement.sha256)
            #expect(try await fixture.client.sources().first?.state == .online)
            let after = try await fixture.page(folder)
            #expect(after.entries.count == 2)
        }

        @Test(.timeLimit(.minutes(2)), arguments: Backend.remote)
        func cancellingAConnectionClosesIt(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            let relay = try #require(fixture.relay)
            _ = try await fixture.services
            relay.mode = .silent
            let model = fixture.form(address: fixture.address())
            model.connect()
            try await eventually("a connection", within: 20) { relay.openCount > 0 }
            model.cancelConnect()
            try await eventually("connections closed", within: 20) { relay.openCount == 0 }
            await model.connectTask?.value
            #expect(!model.isConnecting)
            #expect(model.problem == nil)
            #expect(model.page == .form)
        }

        @Test(.timeLimit(.minutes(3)), arguments: Backend.remote)
        func leavingSuggestionsAndListingsStopsThem(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            let relay = try #require(fixture.relay)
            for index in 0..<8 {
                try fixture.files(2, in: "folder\(index)")
            }

            // Back while folders are being suggested.
            let model = fixture.form(address: fixture.address())
            model.connect()
            if backend == .webdavTLS {
                await model.connectTask?.value
                model.trustCertificate()
            }
            await model.connectTask?.value
            try #require(model.page == .folders, "\(String(describing: model.problem))")
            relay.mode = .silent
            model.back()
            await model.suggestTask?.value
            try await eventually("draft connections closed", within: 30) { relay.openCount == 0 }

            // Away from a folder while it is being listed.
            relay.mode = .pass
            let source = try await fixture.add()
            relay.mode = .silent
            let made = relay.madeCount
            let page = FolderModel(client: fixture.client, folder: FolderRef(sourceId: source.id, path: "folder1"))
            page.appear(order: FolderOrder(), showAll: false, revision: 0)
            try await eventually("skeleton", within: 20) { page.showsSkeleton }
            page.disappear()
            #expect(!page.isReading)
            try await fixture.setup.remove(source: source.id)
            try await eventually("source connections closed", within: 30) { relay.openCount == 0 }
            print("CANCEL \(backend.rawValue): \(relay.madeCount - made) new connections after leaving")
        }

        @Test(.timeLimit(.minutes(2))) func cancellingALocalListingReturnsTheFolder() async throws {
            let fixture = try Fixture(.local)
            defer { fixture.close() }
            try fixture.files(5000, in: "many")
            let source = try await fixture.add()
            let page = FolderModel(client: fixture.client, folder: FolderRef(sourceId: source.id, path: "many"))
            page.appear(order: FolderOrder(), showAll: false, revision: 0)
            try await Task.sleep(for: .milliseconds(20))
            page.disappear()
            #expect(!page.isReading)
            // A loaded source keeps its folder access; removing it gives the
            // access back once nothing is reading there any more.
            try await fixture.setup.remove(source: source.id)
            try await eventually("access returned", within: 30) { fixture.host.folders.activeGrantCount == 0 }
        }
    }
}
