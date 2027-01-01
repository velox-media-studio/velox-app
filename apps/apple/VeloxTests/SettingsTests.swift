import Foundation
import Testing
@testable import Velox

private let zh = SettingsStrings(locale: Locale(identifier: "zh-Hans"))
private let en = SettingsStrings(locale: Locale(identifier: "en"))
private let shanghai = TimeZone(identifier: "Asia/Shanghai")!
private let losAngeles = TimeZone(identifier: "America/Los_Angeles")!

private func epoch(_ year: Int, _ month: Int, _ day: Int, _ hour: Int = 20, _ minute: Int = 14) -> Int64 {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = shanghai
    let parts = DateComponents(year: year, month: month, day: day, hour: hour, minute: minute)
    return Int64(calendar.date(from: parts)!.timeIntervalSince1970)
}

private func now(_ year: Int = 2027, _ month: Int = 1, _ day: Int = 1) -> Date {
    Date(timeIntervalSince1970: Double(epoch(year, month, day, 21, 0)))
}

private func item(_ id: UInt64 = 1, kind: SourceKind = .smb, state: SourceState = .online, titles: UInt64 = 214)
    -> SourceItem
{
    SourceItem(
        id: id, kind: kind, name: "NAS", displayAddress: "192.168.1.20", state: state,
        libraryItemCount: titles)
}

@MainActor
struct SettingsTextTests {
    @Test func summaryCountsSourcesAndOfflineOnes() {
        #expect(zh.summary([]) == "还没有")
        #expect(zh.summary([item(1), item(2)]) == "2 个")
        #expect(zh.summary([item(1), item(2, state: .offline)]) == "2 个，1 个离线")
        #expect(en.summary([item(1)]) == "1 source")
        #expect(en.summary([item(1), item(2, state: .offline)]) == "2 sources, 1 offline")
    }

    @Test func sourceLineSaysWhatIsGoingOn() {
        #expect(zh.sourceLine(item(), scanning: false) == "SMB，在线，214 部在媒体库里")
        #expect(zh.sourceLine(item(), scanning: true) == "SMB，正在扫描，214 部在媒体库里")
        #expect(zh.sourceLine(item(state: .offline), scanning: true).contains("离线"))
        #expect(zh.sourceLine(item(state: .wrongPassword), scanning: false).contains("密码不对"))
        let certificate = Certificate(sha256: "ab", subject: "nas", notBefore: "a", notAfter: "b")
        #expect(
            zh.sourceLine(item(state: .certificateChanged(expected: [], presented: certificate)), scanning: false)
                .contains("证书变了，需要确认"))
        #expect(en.sourceLine(item(titles: 1), scanning: false) == "SMB, Online, 1 title in library")
    }

    @Test func datesAreRelativeForTwoDaysThenWritten() {
        let at = now()
        #expect(zh.date(epoch(2027, 1, 1), now: at, timeZone: shanghai) == "今天 20:14")
        // Yesterday is in the previous year.
        #expect(zh.date(epoch(2026, 12, 31), now: at, timeZone: shanghai) == "昨天 20:14")
        #expect(zh.date(epoch(2026, 12, 26), now: at, timeZone: shanghai) == "2026 年 12 月 26 日")
        #expect(zh.date(epoch(2026, 12, 26), now: now(2026, 12, 31), timeZone: shanghai) == "12 月 26 日")
        #expect(en.date(epoch(2027, 1, 1), now: at, timeZone: shanghai) == "Today 20:14")
        #expect(en.date(epoch(2026, 12, 26), now: at, timeZone: shanghai).hasSuffix(", 2026"))
    }

    @Test func datesFollowTheTimeZone() {
        // 20:14 in Shanghai is 04:14 of the same day in Los Angeles.
        #expect(zh.date(epoch(2027, 1, 1), now: now(), timeZone: losAngeles) == "今天 04:14")
    }

    @Test func lastScanLine() {
        func line(_ source: SourceItem, _ phase: ScanPhase? = nil, added: UInt64? = nil) -> String {
            zh.lastScan(
                source, scan: phase.map { ScanState(sourceId: 1, phase: $0) }, added: added,
                now: now(), timeZone: shanghai)
        }
        var source = item()
        #expect(line(source) == "还没扫描过")
        #expect(
            line(source, .identifying(recognized: 0, filesDone: 64, filesTotal: 105, listingDone: true))
                == "正在扫描，64 / 105")
        #expect(
            line(source, .identifying(recognized: 0, filesDone: 0, filesTotal: 64, listingDone: false))
                == "正在扫描，已看到 64 个文件")
        source.lastScanAtEpochSec = epoch(2027, 1, 1)
        source.lastScanResult = .completed
        #expect(line(source) == "今天 20:14")
        #expect(line(source, added: 3) == "今天 20:14，新增 3 部")
        #expect(line(source, added: 0) == "今天 20:14，没有新片")
        source.lastScanResult = .interrupted
        #expect(line(source) == "没扫完，今天 20:14")
    }

    @Test func removalTextDependsOnTitles() {
        #expect(zh.removalText(items: 0) == "文件不动，以后可以再加回来。")
        #expect(zh.removalText(items: 214).hasPrefix("214 部片子会从媒体库里消失。"))
        #expect(en.removalText(items: 1).hasPrefix("1 title leaves"))
    }
}

struct LibraryRuleTests {
    private let old = [
        LibraryFolderRule(path: "a", included: true, kind: .movie),
        LibraryFolderRule(path: "b", included: true, kind: .show),
        LibraryFolderRule(path: "b/skip", included: false, kind: .auto),
    ]

    @Test func pickingKeepsAddsAndRemoves() {
        let picked = [FolderSelection(path: "a", kind: .movie), FolderSelection(path: "c", kind: .auto)]
        let merged = LibraryRules.merged(old: old, picked: picked)
        #expect(LibraryRules.included(merged).map(\.path) == ["a", "c"])
        #expect(LibraryRules.removed(old: old, picked: ["a", "c"]) == ["b"])
        #expect(LibraryRules.removed(old: old, picked: ["a", "b"]).isEmpty)
    }

    @Test func problemsNameTheirFix() {
        #expect(SourceProblem(item()) == nil)
        #expect(SourceProblem(item(state: .offline)) == .offline)
        #expect(SourceProblem(item(kind: .local, state: .notFound)) == .folderGone)
        #expect(SourceProblem(item(state: .notFound)) == .offline)
        #expect(SourceProblem(item(state: .keychainUnavailable)) == .keychain)
    }

    @Test func appearanceIsRemembered() async {
        await MainActor.run {
            let name = "velox.tests.appearance"
            let defaults = UserDefaults(suiteName: name)!
            defaults.removePersistentDomain(forName: name)
            let first = AppearancePreference(defaults: defaults)
            #expect(first.choice == .system)
            first.choice = .light
            #expect(AppearancePreference(defaults: defaults).choice == .light)
            defaults.removePersistentDomain(forName: name)
        }
    }

    @Test @MainActor func theGraphicsChoiceStartsWithMoltenVKAndIsRemembered() {
        let name = "velox.tests.graphics"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        let first = GraphicsPreference(defaults: defaults) { true }
        #expect(first.choice == .moltenvk)
        var told: [GraphicsChoice] = []
        first.onChange = { told.append($0) }
        first.choice = .metal
        #expect(told == [.metal])
        #expect(GraphicsPreference(defaults: defaults) { true }.choice == .metal)
        defaults.removePersistentDomain(forName: name)
    }

    @Test @MainActor func aDeviceThatCanUseMetalIsOfferedIt() {
        let name = "velox.tests.graphics.supported"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        defaults.set("metal", forKey: GraphicsPreference.key)
        let preference = GraphicsPreference(defaults: defaults) { true }
        #expect(preference.offersChoice)
        #expect(preference.choice == .metal)
        defaults.removePersistentDomain(forName: name)
    }

    @Test @MainActor func aDeviceThatCannotUseMetalIsNotOfferedIt() {
        let name = "velox.tests.graphics.unsupported"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        let preference = GraphicsPreference(defaults: defaults) { false }
        #expect(!preference.offersChoice)
        #expect(preference.choice == .moltenvk)
        defaults.removePersistentDomain(forName: name)
    }

    @Test @MainActor func aStoredMetalChoiceIsNotUsedWhereMetalCannotBe() {
        let name = "velox.tests.graphics.stored"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        defaults.set("metal", forKey: GraphicsPreference.key)
        let preference = GraphicsPreference(defaults: defaults) { false }
        #expect(preference.choice == .moltenvk)
        #expect(defaults.string(forKey: GraphicsPreference.key) == "metal")
        defaults.removePersistentDomain(forName: name)
    }

    @Test @MainActor func metalIsNotLookedForUntilAskedUnlessItWasChosen() {
        let name = "velox.tests.graphics.lazy"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        var checks = 0
        let preference = GraphicsPreference(defaults: defaults) {
            checks += 1
            return true
        }
        #expect(checks == 0)
        #expect(preference.offersChoice)
        #expect(preference.offersChoice)
        #expect(checks == 1)
        defaults.removePersistentDomain(forName: name)
    }

    @Test func twoStatusUpdatesBothApply() {
        var state = SourcesState(sources: [item(1), item(2)])
        state.apply(ScanState(sourceId: 1, phase: .completed(added: 3, unmatched: 0, metadata: .ok)))
        state.apply(ScanState(sourceId: 2, phase: .listing))
        state.apply(SourceStatus(sourceId: 1, state: .offline))
        #expect(state.added == [1: 3])
        #expect(Array(state.scans.keys) == [2])
        #expect(state.source(1)?.state == .offline)
        #expect(state.source(2)?.state == .online)
    }
}

// MARK: - The source page

private nonisolated final class NoSwitchSetup: SourceSetupClient {
    let base: SampleSourceSetupClient
    init(_ base: SampleSourceSetupClient) { self.base = base }
    func startConnect(_ draft: SourceDraft) -> any ConnectAttempt { base.startConnect(draft) }
    func nearbyServers() -> AsyncStream<NearbyUpdate> { base.nearbyServers() }
    func rename(source: UInt64, name: String) async throws { try await base.rename(source: source, name: name) }
    func updateConnection(source: UInt64, update: ConnectionUpdate) -> any SetupOperation<Void> {
        base.updateConnection(source: source, update: update)
    }
    func trustCertificate(source: UInt64, sha256: String) async throws {}
    func setCheckOnOpen(source: UInt64, checkOnOpen: Bool) async throws { throw SourceError.offline }
    func remove(source: UInt64) async throws { try await base.remove(source: source) }
    func libraryFolders(source: UInt64) async throws -> [LibraryFolderRule] {
        try await base.libraryFolders(source: source)
    }
    func setLibraryFolders(source: UInt64, rules: [LibraryFolderRule]) async throws {
        try await base.setLibraryFolders(source: source, rules: rules)
    }
    func suggestFolders(source: UInt64) -> any SetupOperation<FolderSuggestions> {
        base.suggestFolders(source: source)
    }
}

@MainActor
@Suite(.serialized)
struct SourceDetailTests {
    private let id = SampleSourcesClient.nasID

    private func page(
        _ caseName: String = "settings", failingSwitch: Bool = false
    ) async -> SourceDetailModel {
        let sample = SampleSourcesClient(caseName: caseName, locale: zh.locale)
        let store = SourcesStore(client: sample)
        await store.reload()
        let base = SampleSourceSetupClient(sources: sample)
        let setup: any SourceSetupClient = failingSwitch ? NoSwitchSetup(base) : base
        let model = SourceDetailModel(id: id, store: store, setup: setup, locale: zh.locale)
        await model.load()
        return model
    }

    private func wait(_ condition: @MainActor () -> Bool) async {
        for _ in 0..<300 where !condition() {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    private func form(_ model: SourceDetailModel) throws -> SourceSetupModel {
        model.editConnection()
        return try #require(model.sheet)
    }

    @Test func emptyNameIsNotSavedAndSpacesAreTrimmed() async {
        let model = await page()
        #expect(!model.rename("   "))
        #expect(model.rename("  书房  "))
        await model.task?.value
        #expect(model.source?.name == "书房")
    }

    @Test func failedSwitchGoesBack() async {
        let model = await page(failingSwitch: true)
        #expect(model.checkOnOpen)
        model.setCheckOnOpen(false)
        #expect(!model.checkOnOpen)
        await model.task?.value
        #expect(model.checkOnOpen)
        #expect(model.toast != nil)
    }

    @Test func wrongPasswordLeavesTheSourceAsItWas() async throws {
        let model = await page()
        let form = try form(model)
        #expect(form.address == "192.168.1.20" && form.password.isEmpty)
        form.address = "192.168.1.22"
        form.password = "nope"
        form.connect()
        await wait { !form.isConnecting }
        #expect(form.problem != nil)
        #expect(form.outcome == nil)
        #expect(model.source?.displayAddress == "192.168.1.20")
    }

    @Test func cancellingLeavesTheSourceAsItWas() async throws {
        let model = await page()
        let form = try form(model)
        form.address = "192.168.1.26"
        form.connect()
        #expect(form.isConnecting)
        form.cancelConnect()
        #expect(!form.isConnecting)
        try await Task.sleep(for: .milliseconds(50))
        #expect(form.outcome == nil && form.problem == nil)
        #expect(model.source?.displayAddress == "192.168.1.20")
    }

    @Test func certificateIsConfirmedBeforeSaving() async throws {
        let model = await page()
        let form = try form(model)
        form.address = "192.168.1.23"
        form.connect()
        await wait { form.certificatePrompt != nil }
        #expect(model.source?.displayAddress == "192.168.1.20")
        form.trustCertificate()
        await wait { form.outcome != nil }
        model.finishSheet(try #require(form.outcome))
        await model.task?.value
        #expect(model.sheet == nil)
        #expect(model.source?.displayAddress == "192.168.1.23")
    }

    @Test func changedCertificateIsFlagged() async {
        let model = await page("settings-certificate")
        model.showCertificate()
        #expect(model.certificatePrompt != nil)
    }

    @Test func droppingAFolderAsksFirst() async throws {
        let model = await page()
        model.changeFolders()
        let form = try #require(model.sheet)
        #expect(!form.repickChanged)
        form.toggle("影音/动画")
        #expect(form.repickChanged)
        form.save(includingFolders: true)
        #expect(form.confirmingRemoval && form.outcome == nil)
        form.saveRemovingFolders()
        await wait { form.outcome != nil }
        await model.load()
        #expect(model.rules.map(LibraryRules.included)?.map(\.path).sorted() == ["影音/剧集", "影音/电影"].sorted())
    }

    @Test func offlineSourceDoesNotPretendToScan() async {
        let sample = SampleSourcesClient(caseName: "settings", locale: zh.locale)
        let store = SourcesStore(client: sample)
        await store.reload()
        let model = SourceDetailModel(
            id: SampleSourcesClient.webdavID, store: store,
            setup: SampleSourceSetupClient(sources: sample), locale: zh.locale)
        model.rescan()
        #expect(model.toast?.text == "连不上，先检查网络")
        #expect(model.task == nil)
    }

    @Test func removingWhileScanningAndConnecting() async throws {
        let model = await page()
        model.store.start()
        model.rescan()
        await model.task?.value
        await wait { model.isScanning }
        let form = try form(model)
        form.address = "192.168.1.26"
        form.connect()
        model.remove()
        #expect(model.sheet == nil && !form.isConnecting)
        await model.task?.value
        #expect(model.removed)
        #expect(model.source == nil)
    }
}

@Test func licenseListNamesEveryComponentWithItsText() {
    let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .deletingLastPathComponent().appending(path: "Velox/Licenses.json")
    let list = LicenseList.load(from: file)
    let playback = list.group("playback").map(\.name)
    for name in ["mpv", "FFmpeg", "libplacebo", "FriBidi", "MoltenVK"] {
        #expect(playback.contains(name))
    }
    #expect(list.group("core").count > 100)
    for component in list.components {
        #expect(!component.texts.isEmpty, "\(component.name)")
        #expect(component.texts.allSatisfy(list.texts.indices.contains), "\(component.name)")
        #expect(!list.paragraphs(component).isEmpty, "\(component.name)")
    }
    #expect(list.components.filter(\.isPlaybackLGPL).map(\.name) == ["mpv", "FFmpeg", "libplacebo", "FriBidi"])
}

@Test func aboutDocumentsFollowTheInterfaceLanguage() {
    let chinese = Locale(identifier: "zh-Hans")
    let english = Locale(identifier: "en")
    #expect(AboutLinks.privacy(chinese).absoluteString.hasSuffix("/docs/PRIVACY.zh-CN.md"))
    #expect(AboutLinks.privacy(english).absoluteString.hasSuffix("/docs/PRIVACY.md"))
    #expect(AboutLinks.help(chinese).absoluteString.hasSuffix("/docs/SUPPORT.zh-CN.md"))
    #expect(AboutLinks.help(english).absoluteString.hasSuffix("/docs/SUPPORT.md"))
    #expect(AboutLinks.help(Locale(identifier: "zh_TW")).absoluteString.hasSuffix("/docs/SUPPORT.zh-CN.md"))
    for other in ["ja", "ko", "es", "fr", "de", "pt-BR", "it", "ru"] {
        let locale = Locale(identifier: other)
        #expect(AboutLinks.privacy(locale).absoluteString.hasSuffix("/docs/PRIVACY.md"), "\(other)")
        #expect(AboutLinks.help(locale).absoluteString.hasSuffix("/docs/SUPPORT.md"), "\(other)")
    }
}

struct TrackLanguagePreferenceTests {
    private let system = ["zh-Hans-SG", "en-SG", "zh-Hans-SG"]

    @Test @MainActor func nothingChosenFollowsTheFileForSoundAndTheSystemForText() {
        let name = "velox.tests.languages.unset"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        let preference = TrackLanguagePreference(defaults: defaults) { system }
        #expect(preference.audioList == [])
        #expect(preference.subtitleList == ["zh-Hans-SG", "en-SG"])
        defaults.removePersistentDomain(forName: name)
    }

    @Test @MainActor func aChosenLanguageComesFirstAndIsRemembered() {
        let name = "velox.tests.languages.chosen"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        let first = TrackLanguagePreference(defaults: defaults) { system }
        var told = 0
        first.onChange = { told += 1 }
        first.audio = "ja"
        first.subtitle = "en-SG"
        #expect(told == 2)
        let next = TrackLanguagePreference(defaults: defaults) { system }
        #expect(next.audioList == ["ja", "zh-Hans-SG", "en-SG"])
        #expect(next.subtitleList == ["en-SG", "zh-Hans-SG"])
        next.audio = nil
        next.subtitle = nil
        let last = TrackLanguagePreference(defaults: defaults) { system }
        #expect(last.audio == nil && last.subtitle == nil)
        defaults.removePersistentDomain(forName: name)
    }
}
