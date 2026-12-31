import Foundation

/// User-facing error categories. The player shows one plain-language sentence
/// per category and keeps the raw engine text in an expandable details block.
public enum PlayerErrorCategory: String, Sendable, Equatable {
    case fileNotFound
    case permissionDenied
    case unsupportedFormat
    case damagedFile
    /// Loading failed and nothing says that the file is at fault.
    case openFailed
    case other
}

public struct PlayerErrorPresentation: Sendable, Equatable {
    public let category: PlayerErrorCategory
    public let detail: String

    public init(category: PlayerErrorCategory, detail: String) {
        self.category = category
        self.detail = detail
    }
}

enum PlayerErrorSourceKind: Sendable {
    case sourceUnavailable
    case unsupportedFormat
    case audioOutput
    case videoOutput
    case interrupted
    case other
}

enum PlayerErrorClassifier {
    static func presentation(kind: PlayerErrorSourceKind?, code: Int64, message: String) -> PlayerErrorPresentation {
        PlayerErrorPresentation(
            category: category(kind: kind, code: code, message: message),
            detail: message
        )
    }

    static func category(kind: PlayerErrorSourceKind?, code: Int64, message: String) -> PlayerErrorCategory {
        let lower = message.lowercased()
        if lower.contains("permission") || lower.contains("access denied")
            || lower.contains("operation not permitted") || lower.contains("not permitted") {
            return .permissionDenied
        }
        if lower.contains("not found") || lower.contains("no such file")
            || lower.contains("does not exist") {
            return .fileNotFound
        }
        if kind == .unsupportedFormat || lower.contains("unsupported")
            || lower.contains("no decoder") || lower.contains("unknown format")
            || lower.contains("not supported") {
            return .unsupportedFormat
        }
        if lower.contains("failed to recognize") || lower.contains("recognize file format")
            || lower.contains("corrupt") || lower.contains("invalid data")
            || lower.contains("incomplete") || lower.contains("truncated")
            || lower.contains("damaged") || lower.contains("error while decoding")
            || lower.contains("end of file") {
            return .damagedFile
        }
        // The player says this for anything it could not load, a source or a
        // local connection that is gone included.
        if kind == .sourceUnavailable || lower.contains("failed to open")
            || lower.contains("loading failed") {
            return .openFailed
        }
        if kind == .audioOutput || kind == .videoOutput || kind == .interrupted {
            return .other
        }
        return .other
    }
}
