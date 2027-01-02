import SwiftUI
import VeloxPlayer

nonisolated enum PlayerPanelTab: Int, CaseIterable {
    case picture, audio, subtitles, list

    var titleKey: String {
        switch self {
        case .picture: "tab.picture"
        case .audio: "tab.audio"
        case .subtitles: "tab.subtitles"
        case .list: "tab.list"
        }
    }
}

extension PlayerPanelTab {
    nonisolated init(_ page: PanelMemory.Page) {
        switch page {
        case .picture: self = .picture
        case .audio: self = .audio
        case .subtitles: self = .subtitles
        case .list: self = .list
        }
    }

    nonisolated var page: PanelMemory.Page {
        switch self {
        case .picture: .picture
        case .audio: .audio
        case .subtitles: .subtitles
        case .list: .list
        }
    }
}

nonisolated enum PlayerPanelKind: Hashable {
    case tabs(PlayerPanelTab)
    case speed
}

nonisolated enum PlayerPickedFile {
    case subtitle, audio
}

struct PlayerHUD: Equatable {
    var icon: String
    var text: String
    /// Draws a bar, for brightness and volume.
    var level: Double?
}

struct PlayerRipple: Equatable {
    var forward: Bool
    var text: String
    var id: Int
}

/// What is up on the player page. Every transient thing clears itself.
@MainActor
@Observable
final class PlayerPageState {
    var controlsVisible = true
    /// Grows with every touch of a control, which restarts the hiding timer.
    private(set) var interaction = 0
    /// The panel and the file information: one of them at most.
    private var side = PlayerSideSurfaces<PlayerPanelKind>(info: PlayerPageState.argument("-veloxInfo"))
    var panel: PlayerPanelKind? {
        get { side.panel }
        set {
            side.setPanel(newValue)
            if case .tabs(let tab) = newValue { memory.saw(tab.page, defaults: defaults) }
        }
    }
    @ObservationIgnored private let defaults = UserDefaults.standard
    @ObservationIgnored private var memory = PanelMemory(defaults: PlayerPageState.startingDefaults)
    /// UI tests start from the first pages unless they ask for the kept ones.
    private static let startingDefaults: UserDefaults = {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains("-muteForTesting"), !arguments.contains("-veloxKeepPanel") {
            for key in [PanelMemory.moreKey, PanelMemory.tracksKey, PanelMemory.sectionKey] {
                UserDefaults.standard.removeObject(forKey: key)
            }
        }
        #endif
        return .standard
    }()
    /// What the "subtitles and audio" button and its key open.
    var tracksPanel: PlayerPanelKind { .tabs(PlayerPanelTab(memory.tracks)) }
    /// What the "more" button opens for a video with or without a list.
    func morePanel(hasList: Bool) -> PlayerPanelKind { .tabs(PlayerPanelTab(memory.morePage(hasList: hasList))) }
    /// The card stays while the controls hide.
    var infoOpen: Bool {
        get { side.info }
        set { side.setInfo(newValue) }
    }
    /// The buffering line is up, which says what the spinner's words would.
    var sayingNetwork = false
    let scrub = PlayerScrubState()
    /// The half of the list tab last looked at.
    var listSection: PlaylistSection =
        UserDefaults.standard.string(forKey: PanelMemory.sectionKey) == "chapters" ? .chapters : .playlist {
        didSet {
            defaults.set(listSection == .chapters ? "chapters" : "playlist", forKey: PanelMemory.sectionKey)
        }
    }
    private(set) var locked = false
    private(set) var unlockVisible = false
    private(set) var hud: PlayerHUD?
    var toast: ToastMessage?
    private(set) var ripple: PlayerRipple?
    /// The system's file picker, and what it was opened for.
    var picking = false
    private(set) var pickingKind = PlayerPickedFile.subtitle
    @ObservationIgnored var barsNotice = BarsNotice()
    /// Where the file information card is, in the window.
    @ObservationIgnored var infoFrame = CGRect.zero
    /// VoiceOver is on: the unlock button, once up, stays.
    var assistive = false {
        didSet { if locked, assistive != oldValue { revealUnlock() } }
    }

    @ObservationIgnored private var hudTask: Task<Void, Never>?
    @ObservationIgnored private var rippleTask: Task<Void, Never>?
    @ObservationIgnored private var unlockTask: Task<Void, Never>?
    @ObservationIgnored private var rippleCount = 0

    static func argument(_ name: String) -> Bool {
        #if DEBUG
        ProcessInfo.processInfo.arguments.contains(name)
        #else
        false
        #endif
    }

    static func argumentValue(_ name: String) -> String? {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: name), arguments.indices.contains(index + 1) else { return nil }
        return arguments[index + 1]
        #else
        nil
        #endif
    }

    /// UI tests keep the controls up, and can take them away altogether.
    let keepControls = argument("-veloxKeepControls")
    let hideControlsForTest = argument("-veloxHideControls")

    init() {
        switch Self.argumentValue("-veloxPanel") {
        case "picture": panel = .tabs(.picture)
        case "audio": panel = .tabs(.audio)
        case "subtitles": panel = .tabs(.subtitles)
        case "list": panel = .tabs(.list)
        case "chapters":
            panel = .tabs(.list)
            listSection = .chapters
        case "speed": panel = .speed
        default: break
        }
    }

    func show() {
        controlsVisible = true
        interaction += 1
    }

    func hide() {
        if !keepControls { controlsVisible = false }
    }

    func open(_ kind: PlayerPanelKind) {
        panel = panel == kind ? nil : kind
        show()
    }

    func toggleInfo() {
        infoOpen.toggle()
        show()
    }

    func pick(_ kind: PlayerPickedFile) {
        pickingKind = kind
        picking = true
    }

    /// From the button in the panel: the card takes the panel's place.
    func openInfo() {
        infoOpen = true
        show()
    }

    func closePanel() {
        panel = nil
        show()
    }

    /// The next item of the list took over: what was said about the last one goes.
    func itemChanged() {
        clearHUD()
        barsNotice.itemChanged()
        rippleTask?.cancel()
        ripple = nil
    }

    func lock() {
        panel = nil
        infoOpen = false
        locked = true
        controlsVisible = false
        revealUnlock()
    }

    func unlock() {
        locked = false
        unlockVisible = false
        unlockTask?.cancel()
        show()
    }

    func revealUnlock() {
        unlockVisible = true
        unlockTask?.cancel()
        unlockTask = assistive ? nil : expire(after: 3) { $0.unlockVisible = false }
    }

    /// `stays` keeps it up while a finger is still down.
    func flash(_ hud: PlayerHUD, stays: Bool = false) {
        if toast != nil { toast = nil }
        self.hud = hud
        hudTask?.cancel()
        hudTask = stays ? nil : expire(after: 0.9) { $0.hud = nil }
    }

    func clearHUD() {
        hudTask?.cancel()
        hud = nil
    }

    func say(_ text: String, kind: ToastMessage.Kind = .plain) {
        clearHUD()
        toast = ToastMessage(text, kind: kind)
    }

    func splash(forward: Bool, text: String) {
        rippleCount += 1
        ripple = PlayerRipple(forward: forward, text: text, id: rippleCount)
        rippleTask?.cancel()
        rippleTask = expire(after: 0.62) { $0.ripple = nil }
    }

    private func expire(
        after seconds: Double, _ clear: @escaping @MainActor (PlayerPageState) -> Void
    ) -> Task<Void, Never> {
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled, let self else { return }
            clear(self)
        }
    }
}

/// Counts how often each part of the page is drawn, to check that the position
/// only redraws the progress bar. Debug builds, with `-veloxBodyCount`.
@MainActor
enum PlayerDrawCount {
    private static let enabled = PlayerPageState.argument("-veloxBodyCount")
    private static var counts: [String: Int] = [:]

    static func note(_ name: String) {
        guard enabled else { return }
        counts[name, default: 0] += 1
        NSLog("velox-draw %@ %d", name, counts[name] ?? 0)
    }
}
