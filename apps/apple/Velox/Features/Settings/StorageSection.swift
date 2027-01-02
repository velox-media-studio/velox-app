// The storage page: everything the app keeps on this device, by kind, and what
// fills the database.
import SwiftUI

struct StorageSection: View {
    var top: CGFloat = 0
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @State private var usage: StorageUsage?
    /// Bumped after a clear, to measure again.
    @State private var generation = 0
    @State private var confirming: StorageKind?
    @State private var clearing: StorageKind?
    @State private var failed: StorageKind?

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }
    private var palette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            total
            if let usage {
                SettingsGroup(top: 26) {
                    ForEach(StorageRules.shown(usage), id: \.kind) { item in
                        kindRow(item)
                    }
                }
                database(usage.database)
            }
            Text(verbatim: strings("storage.footer"))
                .sourceFont(13, style: .footnote)
                .foregroundStyle(palette.dimText)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 12)
                .padding(.top, 16)
        }
        .padding(.top, top)
        .task(id: generation) { usage = await app.storage.usage() }
        .alert(
            strings(confirming == .previews ? "previews.clear.title" : "cache.clear.title"),
            isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
            presenting: confirming
        ) { kind in
            Button(strings("cancel"), role: .cancel) {}
            Button(strings("cache.clear.confirm"), role: .destructive) { clear(kind) }
        } message: { kind in
            Text(verbatim: strings(kind == .previews ? "previews.clear.text" : "cache.clear.text"))
        }
    }

    // MARK: Total

    private var total: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: strings("storage.total"))
                .sourceFont(13, style: .footnote)
                .foregroundStyle(palette.dimText)
            Text(verbatim: usage.map { strings.cacheSize($0.totalBytes) } ?? strings("storage.measuring"))
                .sourceFont(28, .bold, style: .title2)
                .foregroundStyle(palette.text)
                .accessibilityIdentifier("storageTotal")
            bar
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.surface)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .accessibilityElement(children: .combine)
    }

    private var bar: some View {
        let shown = usage.map { usage in usage.items.filter { $0.bytes > 0 } } ?? []
        let total = Double(usage?.totalBytes ?? 0)
        return GeometryReader { proxy in
            // Kinds are split by a 2 pt gap, as in the design.
            let room = max(proxy.size.width - 2 * CGFloat(max(shown.count - 1, 0)), 0)
            HStack(spacing: 2) {
                if total > 0 {
                    ForEach(shown, id: \.kind) { item in
                        // A sliver for anything at all, so small kinds still show.
                        let share = max(Double(item.bytes) / total, 0.006)
                        Rectangle().fill(item.kind.color(palette)).frame(width: room * share)
                    }
                }
                Spacer(minLength: 0)
            }
        }
        .frame(height: 10)
        .background(palette.raisedSurface)
        .clipShape(Capsule())
        .accessibilityHidden(true)
    }

    // MARK: Kinds

    private func kindRow(_ item: StorageItem) -> some View {
        let canClear = StorageRules.clearable(item.kind) && item.bytes > 0
        let detail = failed == item.kind ? strings("toast.failed") : files(item.files)
        return HStack(spacing: 13) {
            Circle().fill(item.kind.color(palette)).frame(width: 10, height: 10)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: strings("storage.kind." + item.kind.rawValue))
                    .sourceFont(15, .medium)
                    .foregroundStyle(palette.text)
                Text(verbatim: detail)
                    .sourceFont(13, style: .footnote)
                    .foregroundStyle(palette.dimText)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // The clear action sits under the size, so every size stays on the same right edge.
            VStack(alignment: .trailing, spacing: 2) {
                size(item.bytes)
                if canClear {
                    Button(strings("cache.clear.confirm")) { confirming = item.kind }
                        .buttonStyle(.plain)
                        .sourceFont(13, style: .footnote)
                        .foregroundStyle(clearing == item.kind ? palette.dimText : palette.lampText)
                        .disabled(clearing != nil)
                        .accessibilityIdentifier("storageClear-\(item.kind.rawValue)")
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(minHeight: settingsTwoLineRowHeight)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("storage-\(item.kind.rawValue)")
    }

    /// Sizes in one column line up digit for digit.
    private func size(_ bytes: UInt64) -> some View {
        Text(verbatim: strings.cacheSize(bytes))
            .monospacedDigit()
            .sourceFont(14)
            .foregroundStyle(palette.dimText)
    }

    private func files(_ count: UInt64) -> String {
        guard count > 0 else { return strings("storage.empty") }
        return strings(count == 1 ? "storage.files.one" : "storage.files", Int(count))
    }

    private func clear(_ kind: StorageKind) {
        clearing = kind
        Task {
            do {
                switch kind {
                case .images: try await app.imageCache.clear()
                case .previews: try await app.previewCache.clear()
                default: break
                }
                failed = nil
            } catch {
                failed = kind
            }
            clearing = nil
            generation += 1
        }
    }

    // MARK: Database

    @ViewBuilder
    private func database(_ db: DatabaseUsage) -> some View {
        SettingsGroup(title: strings("storage.kind.database"), top: 26) {
            value(strings("storage.database.data"), db.dataBytes)
            value(strings("storage.database.free"), db.freeBytes, detail: strings("storage.database.free.detail"))
            value(strings("storage.database.wal"), db.walBytes)
            if db.otherBytes > 0 {
                value(strings("storage.database.shared"), db.otherBytes)
            }
        }
        if db.unreadable {
            Text(verbatim: strings("storage.database.unreadable"))
                .sourceFont(13, style: .footnote)
                .foregroundStyle(palette.dimText)
                .padding(.horizontal, 12)
                .padding(.top, 10)
        }
        let tables = StorageRules.tables(db)
        if !tables.named.isEmpty {
            SettingsGroup(title: strings("storage.database.tables"), top: 26) {
                let largest = Double(max(tables.named.first?.bytes ?? 1, 1))
                ForEach(tables.named, id: \.name) { table in
                    tableRow(table, share: Double(table.bytes) / largest)
                }
                if let rest = tables.rest {
                    value(strings("storage.database.moreTables", rest.count), rest.bytes)
                }
            }
        }
    }

    private func value(_ title: String, _ bytes: UInt64, detail: String? = nil) -> some View {
        SettingsRow(title: title, detail: detail) {
            size(bytes)
        }
        .accessibilityElement(children: .combine)
    }

    /// A table name, as SQLite has it, with a bar for its size against the largest table.
    private func tableRow(_ table: DatabaseTableUsage, share: Double) -> some View {
        HStack(spacing: 13) {
            VStack(alignment: .leading, spacing: 7) {
                Text(verbatim: table.name)
                    .font(.system(size: 14, weight: .medium, design: .monospaced))
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                GeometryReader { proxy in
                    Capsule().fill(StorageKind.database.color(palette))
                        .frame(width: proxy.size.width * min(max(share, 0.02), 1))
                }
                .frame(height: 4)
                .background(palette.raisedSurface)
                .clipShape(Capsule())
                .accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            size(table.bytes)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: settingsRowHeight)
        .accessibilityElement(children: .combine)
    }
}

extension StorageKind {
    /// The same colour in the bar and beside the row, as in design/ui.html.
    func color(_ palette: VeloxPalette) -> Color {
        switch self {
        case .app: Color(hex: 0x8B8780)
        case .database: Color(hex: 0x7FB2FF)
        case .images: palette.lampFill
        case .folderListings: Color(hex: 0x8FD6A5)
        case .previews: Color(hex: 0xC9A0FF)
        case .subtitles: Color(hex: 0xFF9F8A)
        case .documents: Color(hex: 0x6FD3D0)
        case .other: Color(hex: 0x6F6B64)
        }
    }
}
