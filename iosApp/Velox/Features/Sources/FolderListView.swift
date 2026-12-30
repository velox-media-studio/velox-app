// The scrolling part of a folder: list or grid. Short folders lay out every
// entry; long ones create only the rows on screen and get a fast-scroll rail.
import SwiftUI

/// Counts the entry views that exist, for the tests of long lists.
@MainActor
enum FolderRowCensus {
    static var alive = 0
    static var peak = 0

    static func reset() {
        alive = 0
        peak = 0
    }
}

struct FolderListView: View {
    let model: FolderModel
    let session: SourcesSession
    let layout: FolderLayout
    let mode: FolderViewMode
    @Binding var selection: String?
    /// The footer row of the local folders page.
    var footer: AnyView? = nil

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1
    @State private var position = ScrollPosition()
    @State private var offset: CGFloat = 0
    @State private var viewport: CGFloat = 800
    @State private var width: CGFloat = 390
    @State private var scrolling = false
    @State private var infoEntry: String?
    @State private var typed = ""
    @State private var typedAt = Date.distantPast
    @FocusState private var focused: Bool

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var entries: [FolderEntry] { model.entries }
    private var isLarge: Bool { entries.count > SourceRules.largeFolder }
    private var inset: CGFloat { layout == .phone ? 12 : layout == .mac ? 10 : 18 }
    private var trailingInset: CGFloat { isLarge ? (layout == .phone ? 54 : 60) : inset }

    private var gridColumns: Int {
        if typeSize.isAccessibilitySize { return layout == .phone ? 1 : 2 }
        switch layout {
        case .phone: return 2
        case .pad: return width > 800 ? 4 : 3
        case .mac: return max(2, Int(width / 210))
        }
    }

    private var columns: Int { mode == .grid ? gridColumns : 1 }
    private var gridSpacing: (x: CGFloat, y: CGFloat) { layout == .phone ? (12, 16) : (18, 22) }
    private var gridPadding: CGFloat { layout == .phone ? 8 : 8 }

    /// Height of one row of a long list, which all have to match.
    private var rowHeight: CGFloat {
        if mode == .grid {
            let count = CGFloat(columns)
            let card = (width - inset - trailingInset - gridPadding * 2 - gridSpacing.x * (count - 1)) / count
            return (card * 9 / 16 + 7 + 36 * scale + gridSpacing.y).rounded()
        }
        return (layout.rowHeight * max(1, scale)).rounded()
    }

    var body: some View {
        ScrollView {
            if isLarge { longList } else { shortList }
        }
        .scrollPosition($position)
        .scrollIndicators(isLarge ? .hidden : .automatic)
        .onScrollGeometryChange(for: CGRect.self) { geometry in
            CGRect(
                x: 0, y: geometry.contentOffset.y + geometry.contentInsets.top,
                width: geometry.containerSize.width, height: geometry.containerSize.height
            )
        } action: { _, value in
            offset = value.minY
            width = value.width
            viewport = value.height
        }
        .onScrollPhaseChange { _, phase in scrolling = phase != .idle }
        .overlay(alignment: .trailing) {
            if isLarge {
                FolderRail(
                    entries: entries, field: session.order.field, layout: layout, locale: session.locale,
                    fraction: fraction, scrolling: scrolling, label: session.strings("rail")
                ) { value in
                    position.scrollTo(y: value * max(0, contentHeight - viewport))
                }
            }
        }
        .modifier(FolderKeyboard(isEnabled: layout != .phone, focused: $focused, onKey: handleKey))
        .onAppear { revealOrigin() }
        .onChange(of: entries.first?.id) { revealOrigin() }
    }

    private var rowCount: Int { (entries.count + columns - 1) / columns }
    private var contentHeight: CGFloat { CGFloat(rowCount) * rowHeight }
    private var fraction: CGFloat { min(1, max(0, offset / max(1, contentHeight - viewport))) }

    private var longList: some View {
        let range = SourceRules.visibleRange(
            offset: offset, viewport: viewport, rowHeight: rowHeight, count: entries.count, columns: columns
        )
        let cardWidth = (width - inset - trailingInset - gridPadding * 2 - gridSpacing.x * CGFloat(columns - 1))
            / CGFloat(columns)
        return ZStack(alignment: .topLeading) {
            ForEach(Array(zip(range, entries[range])), id: \.1.id) { index, entry in
                Group {
                    if mode == .grid {
                        cell(entry, fixedHeight: rowHeight - gridSpacing.y)
                            .frame(width: max(0, cardWidth))
                            .offset(
                                x: gridPadding + CGFloat(index % columns) * (cardWidth + gridSpacing.x),
                                y: CGFloat(index / columns) * rowHeight
                            )
                    } else {
                        cell(entry, fixedHeight: rowHeight)
                            .offset(y: CGFloat(index) * rowHeight)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: contentHeight, maxHeight: contentHeight, alignment: .topLeading)
        .padding(.leading, inset)
        .padding(.trailing, trailingInset)
    }

    @ViewBuilder
    private var shortList: some View {
        if mode == .grid {
            LazyVGrid(
                columns: Array(repeating: GridItem(.flexible(), spacing: gridSpacing.x, alignment: .top), count: columns),
                spacing: gridSpacing.y
            ) {
                ForEach(entries) { cell($0, fixedHeight: nil) }
            }
            .padding(.horizontal, inset + gridPadding)
            .padding(.vertical, layout == .phone ? 4 : layout == .mac ? 16 : 12)
        } else {
            LazyVStack(spacing: 0) {
                ForEach(entries) { cell($0, fixedHeight: nil) }
                if let footer { footer }
            }
            .padding(.horizontal, inset)
            .padding(.top, layout == .mac ? 4 : 0)
        }
    }

    private func info(_ entry: FolderEntry) -> EntryInfo {
        let strings = session.strings
        return EntryInfo(
            entry: entry, summary: model.summaries[entry.path],
            badges: strings.badges(entry, details: session.details(entry)), strings: strings, stale: model.isStale
        )
    }

    @ViewBuilder
    private func cellContent(_ info: EntryInfo, selected: Bool, fixedHeight: CGFloat?) -> some View {
        if mode == .grid {
            FolderCard(info: info, palette: palette, layout: layout, selected: selected, fixedHeight: fixedHeight)
        } else if layout == .phone {
            PhoneRow(info: info, palette: palette, fixedHeight: fixedHeight)
        } else {
            TableRow(
                info: info, palette: palette, layout: layout, selected: selected, fixedHeight: fixedHeight
            )
        }
    }

    private func cell(_ entry: FolderEntry, fixedHeight: CGFloat?) -> some View {
        let info = info(entry)
        let selected = layout == .mac && selection == entry.id
        let open = {
            selection = entry.id
            session.activate(entry, in: model)
        }
        return cellContent(info, selected: selected, fixedHeight: fixedHeight)
            .contentShape(Rectangle())
            .modifier(ClickToOpen(layout: layout, select: {
                selection = entry.id
                focused = true
            }, open: open))
            .modifier(EntryContextMenu(info: info, palette: palette, layout: layout) {
                EntryMenuItems(entry: entry, model: model, session: session) { infoEntry = entry.id }
            })
            .modifier(FileInfoPresentation(
                isPresented: Binding(get: { infoEntry == entry.id }, set: { if !$0 { infoEntry = nil } }),
                entry: entry, location: session.location(of: model.folder), session: session, layout: layout
            ))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: session.strings.spoken(
                entry, summary: info.summary, details: session.details(entry)
            )))
            .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
            .accessibilityAction { open() }
            .accessibilityAction(named: Text(verbatim: session.strings("menu.info"))) { infoEntry = entry.id }
            .accessibilityIdentifier("sourceRow-\(entry.name)")
            .onAppear {
                FolderRowCensus.alive += 1
                FolderRowCensus.peak = max(FolderRowCensus.peak, FolderRowCensus.alive)
                if let wanted = session.showsInfoFor, entry.name.hasPrefix(wanted) {
                    session.showsInfoFor = nil
                    Task {
                        try? await Task.sleep(for: .milliseconds(600))
                        infoEntry = entry.id
                    }
                }
            }
            .onDisappear { FolderRowCensus.alive -= 1 }
    }

    /// Coming back up, the folder we came from is selected and on screen.
    private func revealOrigin() {
        guard let origin = session.cameFrom, let index = entries.firstIndex(where: { $0.path == origin }) else {
            if layout == .mac, mode == .list, selection == nil { selection = entries.first?.id }
            return
        }
        selection = origin
        session.cameFrom = nil
        reveal(index)
    }

    private func reveal(_ index: Int) {
        let height = isLarge ? rowHeight : mode == .grid ? rowHeight : layout.rowHeight * max(1, scale)
        let top = CGFloat(index / columns) * height
        if top < offset {
            position.scrollTo(y: top)
        } else if top + height > offset + viewport {
            position.scrollTo(y: top + height - viewport)
        }
    }

    // MARK: Keyboard

    private func select(_ index: Int?) {
        guard let index, entries.indices.contains(index) else { return }
        selection = entries[index].id
        reveal(index)
    }

    private func handleKey(_ press: KeyPress) -> KeyPress.Result {
        guard !press.modifiers.contains(.command), !press.modifiers.contains(.control) else { return .ignored }
        let current = entries.firstIndex { $0.id == selection }
        func move(_ delta: Int) -> KeyPress.Result {
            select(SourceRules.movedSelection(current, by: delta, count: entries.count))
            return .handled
        }
        switch press.key {
        case .upArrow: return move(-columns)
        case .downArrow: return move(columns)
        case .leftArrow where columns > 1: return move(-1)
        case .rightArrow where columns > 1: return move(1)
        case .return:
            if let current { session.activate(entries[current], in: model) }
            return .handled
        case .delete, KeyEquivalent("\u{7F}"):
            session.goUp()
            return .handled
        default:
            let characters = press.characters
            guard let first = characters.unicodeScalars.first, first.value > 32, first.value < 0xF700 else {
                return .ignored
            }
            if Date().timeIntervalSince(typedAt) > 0.9 { typed = "" }
            typedAt = Date()
            typed += characters
            select(SourceRules.typeAheadIndex(entries, typed: typed))
            return .handled
        }
    }
}

private struct FolderKeyboard: ViewModifier {
    let isEnabled: Bool
    var focused: FocusState<Bool>.Binding
    let onKey: (KeyPress) -> KeyPress.Result

    func body(content: Content) -> some View {
        if isEnabled {
            content
                .focusable()
                .focused(focused)
                .focusEffectDisabled()
                .onKeyPress(phases: [.down, .repeat], action: onKey)
                .onAppear { focused.wrappedValue = true }
        } else {
            content
        }
    }
}

/// Mac: one click selects, two open. Elsewhere one tap opens.
private struct ClickToOpen: ViewModifier {
    let layout: FolderLayout
    let select: () -> Void
    let open: () -> Void

    func body(content: Content) -> some View {
        #if os(macOS)
        content
            .gesture(TapGesture(count: 2).onEnded { open() })
            .simultaneousGesture(TapGesture().onEnded { select() })
        #else
        Button(action: open) { content }.buttonStyle(.plain)
        #endif
    }
}

private struct EntryContextMenu<Items: View>: ViewModifier {
    let info: EntryInfo
    let palette: VeloxPalette
    let layout: FolderLayout
    @ViewBuilder let items: () -> Items

    func body(content: Content) -> some View {
        #if os(macOS)
        content.contextMenu { items() }
        #else
        content.contextMenu { items() } preview: { EntryMenuPreview(info: info, palette: palette) }
        #endif
    }
}

/// Scale on the right edge of a long list. Dragging it shows a bubble saying
/// where the list is.
struct FolderRail: View {
    let entries: [FolderEntry]
    let field: FolderSortField
    let layout: FolderLayout
    let locale: Locale
    let fraction: CGFloat
    let scrolling: Bool
    let label: String
    let jump: (CGFloat) -> Void

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dragging = false
    @State private var lingering = false

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    private var ticks: [String] {
        var previous = ""
        return (0..<9).map { step in
            let index = Int((Double(step) / 8 * Double(entries.count - 1)).rounded())
            let text = text(at: index, detailed: false)
            // The same letter or year is written once.
            if text == previous { return "" }
            previous = text
            return text
        }
    }

    private func text(at index: Int, detailed: Bool) -> String {
        guard entries.indices.contains(index) else { return "" }
        return RailLabel.text(for: entries[index], field: field, detailed: detailed, locale: locale)
    }

    private var current: String {
        text(at: Int((Double(fraction) * Double(entries.count - 1)).rounded()), detailed: true)
    }

    var body: some View {
        GeometryReader { proxy in
            let height = proxy.size.height
            ZStack(alignment: .topTrailing) {
                VStack(alignment: .trailing, spacing: 0) {
                    ForEach(Array(ticks.enumerated()), id: \.offset) { index, tick in
                        if index > 0 { Spacer(minLength: 0) }
                        Text(verbatim: tick)
                            .font(.system(size: 11, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(palette.dimText)
                            .lineLimit(1)
                            .fixedSize()
                    }
                }
                .frame(maxHeight: .infinity)
                .padding(.trailing, layout == .phone ? 9 : 12)
                RoundedRectangle(cornerRadius: 2)
                    .fill(palette.lampFill)
                    .frame(width: 3, height: 26)
                    .offset(y: fraction * height - 13)
                    .padding(.trailing, 2)
                if dragging || lingering {
                    Text(verbatim: current)
                        .font(.system(size: 16))
                        .foregroundStyle(palette.background)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 9)
                        .background(palette.text, in: Capsule())
                        .fixedSize()
                        .offset(x: -52, y: fraction * height - 20)
                        .transition(reduceMotion ? .opacity : .scale(scale: 0.85, anchor: .trailing).combined(with: .opacity))
                        .accessibilityIdentifier("sourceRailBubble")
                }
            }
            .frame(width: proxy.size.width, height: height, alignment: .topTrailing)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        dragging = true
                        jump(min(1, max(0, value.location.y / max(1, height))))
                    }
                    .onEnded { _ in dragging = false }
            )
        }
        .frame(width: 44)
        .padding(.top, 6)
        .padding(.bottom, layout == .phone ? 24 : 20)
        .animation(VeloxMotion.quick, value: dragging || lingering)
        .task(id: scrolling) {
            if scrolling {
                lingering = true
            } else {
                try? await Task.sleep(for: .milliseconds(700))
                if !Task.isCancelled { lingering = false }
            }
        }
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityValue(Text(verbatim: current))
        .accessibilityAdjustableAction { direction in
            let step: CGFloat = direction == .increment ? 0.1 : -0.1
            jump(min(1, max(0, fraction + step)))
        }
        .accessibilityIdentifier("sourceRail")
    }
}
