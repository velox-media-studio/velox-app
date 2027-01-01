// What a toast says, and how long it stays.
import Foundation

struct ToastMessage: Equatable, Identifiable {
    enum Kind: Equatable {
        case plain
        case success
        case problem
        case progress
    }

    let id: UUID
    var text: String
    var kind: Kind
    var undo: (() -> Void)?

    init(_ text: String, kind: Kind = .plain, id: UUID = UUID(), undo: (() -> Void)? = nil) {
        self.id = id
        self.text = text
        self.kind = kind
        self.undo = undo
    }

    /// Each message is its own: the same words said again start over.
    static func == (left: ToastMessage, right: ToastMessage) -> Bool { left.id == right.id }

    /// How long it stays, in seconds. With a button it leaves time to reach it,
    /// and more with VoiceOver on.
    func duration(voiceOver: Bool = false) -> Double {
        #if DEBUG
        // UI tests find a toast only once the app is idle, which playback delays.
        if ProcessInfo.processInfo.arguments.contains("-veloxLongToasts") { return 40 }
        #endif
        if undo != nil { return voiceOver ? 20 : 6 }
        return text.count > 14 ? 3.5 : 2.2
    }
}
