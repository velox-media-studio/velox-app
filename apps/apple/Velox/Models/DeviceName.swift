// What the app calls the device it runs on: "This iPhone", "This iPad" or
// "This Mac". Every screen asks here, so that they all say the same.
import Foundation

nonisolated enum DeviceName {
    static func name(_ locale: Locale) -> String {
        L10n.string("s.device." + kind, locale: locale, table: "Sources")
    }

    /// The product name alone, for servers that list signed-in devices. Never
    /// the name the user gave the device.
    static var generic: String {
        switch kind {
        case "ipad": "iPad"
        case "mac": "Mac"
        default: "iPhone"
        }
    }

    /// For the middle of a sentence.
    static func inSentence(_ locale: Locale) -> String {
        let name = name(locale)
        return name.hasPrefix("This ") ? "this " + name.dropFirst(5) : name
    }

    /// From the hardware model, which needs no UIKit.
    private static let kind: String = {
        #if os(iOS)
        var info = utsname()
        uname(&info)
        let machine = withUnsafeBytes(of: &info.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        let model = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] ?? machine
        return model.hasPrefix("iPad") ? "ipad" : "iphone"
        #else
        return "mac"
        #endif
    }()
}
