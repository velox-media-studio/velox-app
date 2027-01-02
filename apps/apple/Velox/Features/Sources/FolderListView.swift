// The scrolling part of a folder: list or grid. Short folders lay out every
// entry; long ones create only the rows on screen and get a fast-scroll rail.
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

#if DEBUG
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
#endif

/// Whether some text field has the keyboard.
@MainActor
private func isEditingText() -> Bool {
    #if os(macOS)
    return NSApp.keyWindow?.firstResponder is NSText
    #else
    func editing(_ view: UIView) -> Bool {
        (view.isFirstResponder && view is UITextInput) || view.subviews.contains(where: editing)
    }
    return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        .flatMap(\.windows).contains(where: editing)
    #endif
}

struct FolderListView: View {
    let page: FolderPageState
    let session: SourcesSession
    let layout: FolderLayout
    let mode: FolderViewMode
    /// The footer row of the local folders page.
    var footer: AnyView? = nil

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1
    @State private var position: ScrollPosition
    /// Only the rail reads the exact offset; the list reads the top row.
    @State private var scroll: FolderScroll
    @State private var scrolling = false
    @State private var infoEntry: String?
    @State private var typed = ""
    @State private var typedAt = Date.distantPast
    @FocusState private var focused: Bool
    /// Whether some name of a long folder needs a second line. Worked out when
    /// the entries or the width change, not while scrolling.
    @State private var longNames = false
    @ScaledMetric(relativeTo: .body) private var check: CGFloat = 17

    init(page: FolderPageState, session: SourcesSession, layout: FolderLayout, mode: FolderViewMode) {
        self.page = page
        self.session = session
        self.layout = layout
        self.mode = mode
        _scroll = State(initialValue: FolderScroll(offset: page.offset))
        _position = State(initialValue: page.offset > 0
            ? ScrollPosition(point: CGPoint(x: 0, y: page.offset)) : ScrollPosition())
    }

    private var model: FolderModel { page.model }
    private var selection: String? {
        get { page.selection }
        nonmutating set { page.selection = newValue }
    }
    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var entries: [FolderEntry] { model.entries }
    private var isLarge: Bool { entries.count > SourceRules.largeFolder }
    private var inset: CGFloat { layout == .phone ? 12 : layout == .mac ? 10 : 18 }
    private var trailingInset: CGFloat { isLarge ? (layout == .phone ? 54 : 60) : inset }

    private var gridColumns: Int {
        if typeSize.isAccessibilitySize { return layout == .phone ? 1 : 2 }
        switch layout {
        case .phone: return 2
        case .pad: return scroll.width > 800 ? 4 : 3
        case .mac: return max(2, Int(scroll.width / 210))
        }
    }

    private var columns: Int { mode == .grid ? gridColumns : 1 }
    private var gridSpacing: (x: CGFloat, y: CGFloat) { layout == .phone ? (12, 16) : (18, 22) }
    private var gridPadding: CGFloat { layout == .phone ? 8 : 8 }

    /// Height of one row of a long list, which all have to match.
    private var rowHeight: CGFloat {
        if mode == .grid {
            let count = CGFloat(columns)
            let card = (scroll.width - inset - trailingInset - gridPadding * 2 - gridSpacing.x * (count - 1)) / count
            return (card * 9 / 16 + 7 + (36 + (longNames ? 19 : 0)) * scale + gridSpacing.y).rounded()
        }
        let second = longNames ? (nameSize * 1.25 * scale).rounded() : 0
        return (layout.rowHeight * max(1, scale)).rounded() + second
    }

    private var nameSize: CGFloat { mode == .grid ? 13.5 : layout == .phone ? 15 : layout.nameSize }

    private var cardWidth: CGFloat {
        (scroll.width - inset - trailingInset - gridPadding * 2 - gridSpacing.x * CGFloat(columns - 1))
            / CGFloat(columns)
    }

    /// The room a name has in a row or card; nothing before the list is laid out.
    private func nameWidth(_ entry: FolderEntry?) -> CGFloat? {
        guard scroll.width > 0 else { return nil }
        if mode == .grid { return max(0, cardWidth) }
        let row = scroll.width - inset - trailingInset
        let marked = entry.map { $0.isFolder || (!$0.isEmptyFile && $0.isSeen) } ?? true
        if layout == .phone {
            return row - 16 - layout.thumbWidth - 12 - (marked ? 12 + check : 0)
        }
        if typeSize.isAccessibilitySize { return row - 20 - layout.thumbWidth - 2 * layout.columns.spacing - 18 }
        let table = layout.columns
        return row - 20 - layout.thumbWidth - 5 * table.spacing - table.size - table.date - table.length - 18
    }

    private func measureNames() {
        longNames = isLarge && SourceRules.needsTwoLines(
            entries, width: Double(nameWidth(nil) ?? 0), fontSize: Double(nameSize * scale))
    }

    private var hiddenCount: UInt64? {
        SourceRules.hiddenHint(
            complete: model.snapshot?.complete == true, hidden: model.snapshot?.hiddenOtherCount ?? 0,
            showAll: session.showAll, entries: entries.count)
    }

    @ViewBuilder
    private var hiddenHint: some View {
        if let hiddenCount {
            let strings = session.strings
            Button {
                session.showAll = true
            } label: {
                let count = Text(verbatim: strings.moreHidden(hiddenCount))
                let action = Text(verbatim: strings("moreHidden.show")).foregroundStyle(palette.lampText)
                Text("\(count)  \(action)")
                    .sourceFont(13, style: .footnote)
                    .foregroundStyle(palette.dimText)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sourceHiddenHint")
        }
    }

    var body: some View {
        ScrollView {
            if isLarge {
                VStack(spacing: 0) {
                    longList
                    hiddenHint.padding(.horizontal, inset)
                }
            } else {
                shortList
            }
        }
        .scrollPosition($position)
        .scrollIndicators(isLarge ? .hidden : .automatic)
        .onScrollGeometryChange(for: CGRect.self) { geometry in
            CGRect(
                x: 0, y: geometry.contentOffset.y + geometry.contentInsets.top,
                width: geometry.containerSize.width, height: geometry.containerSize.height
            )
        } action: { _, value in
            page.offset = value.minY
            scroll.resize(width: value.width, viewport: value.height)
            scroll.move(to: value.minY, rowHeight: rowHeight)
        }
        .onChange(of: rowHeight) { scroll.move(to: scroll.offset, rowHeight: rowHeight) }
        .onScrollPhaseChange { _, phase in scrolling = phase != .idle }
        .overlay(alignment: .trailing) {
            if isLarge {
                FolderRail(
                    entries: entries, field: session.order.field, scale: model.railScale, layout: layout,
                    locale: session.locale, scroll: scroll, contentHeight: contentHeight, scrolling: scrolling,
                    label: session.strings("rail")
                ) { value in
                    position.scrollTo(y: value * max(0, contentHeight - scroll.viewport))
                }
            }
        }
        .modifier(FolderKeyboard(isEnabled: layout != .phone, focused: $focused, onKey: handleKey))
        .onAppear {
            measureNames()
            revealOrigin()
        }
        .onChange(of: entries) { measureNames() }
        .onChange(of: scroll.width) { measureNames() }
        .onChange(of: scale) { measureNames() }
        .onChange(of: entries.first?.id) { revealOrigin() }
    }

    private var rowCount: Int { (entries.count + columns - 1) / columns }
    private var contentHeight: CGFloat { CGFloat(rowCount) * rowHeight }

    private var longList: some View {
        let range = SourceRules.visibleRange(
            offset: Double(scroll.firstRow) * rowHeight, viewport: scroll.viewport, rowHeight: rowHeight,
            count: entries.count, columns: columns
        )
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
            .scrollTargetLayout()
            .padding(.horizontal, inset + gridPadding)
            .padding(.vertical, layout == .phone ? 4 : layout == .mac ? 16 : 12)
            hiddenHint.padding(.horizontal, inset)
        } else {
            LazyVStack(spacing: 0) {
                ForEach(entries) { cell($0, fixedHeight: nil) }
                if let footer { footer }
                hiddenHint
            }
            .scrollTargetLayout()
            .padding(.horizontal, inset)
            .padding(.top, layout == .mac ? 4 : 0)
        }
    }

    private func cell(_ entry: FolderEntry, fixedHeight: CGFloat?) -> some View {
        FolderCell(
            entry: entry, summary: model.summaries[entry.path],
            selected: layout != .phone && selection == entry.id, showsInfo: infoEntry == entry.id,
            stale: model.isOffline, fixedHeight: fixedHeight, nameWidth: nameWidth(entry),
            nameLines: isLarge && !longNames ? 1 : 2, layout: layout, mode: mode, page: page,
            session: session,
            select: {
                selection = entry.id
                focused = true
            },
            setShowsInfo: { infoEntry = $0 ? entry.id : nil }
        )
        .equatable()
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
        // Rows of a short list are as tall as their names make them.
        guard isLarge else {
            position.scrollTo(id: entries[index].id)
            return
        }
        let height = rowHeight
        let top = CGFloat(index / columns) * height
        if top < scroll.offset {
            position.scrollTo(y: top)
        } else if top + height > scroll.offset + scroll.viewport {
            position.scrollTo(y: top + height - scroll.viewport)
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

/// One entry of the list or grid. A scroll step leaves every cell that stays on
/// screen as it is: only a change of what it shows builds it again.
private struct FolderCell: View, Equatable {
    let entry: FolderEntry
    let summary: FolderSummary?
    let selected: Bool
    let showsInfo: Bool
    let stale: Bool
    let fixedHeight: CGFloat?
    let nameWidth: CGFloat?
    let nameLines: Int
    let layout: FolderLayout
    let mode: FolderViewMode
    let page: FolderPageState
    let session: SourcesSession
    let select: () -> Void
    let setShowsInfo: (Bool) -> Void
    @Environment(\.colorScheme) private var colorScheme

    nonisolated static func == (a: FolderCell, b: FolderCell) -> Bool {
        MainActor.assumeIsolated {
            a.entry == b.entry && a.summary == b.summary && a.selected == b.selected && a.showsInfo == b.showsInfo
                && a.stale == b.stale && a.fixedHeight == b.fixedHeight && a.nameWidth == b.nameWidth && a.nameLines == b.nameLines && a.layout == b.layout && a.mode == b.mode
                && a.page === b.page
        }
    }

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        let strings = session.strings
        let info = EntryInfo(
            entry: entry, summary: summary,
            badges: entry.isEmptyFile ? [] : strings.badges(entry, details: session.details(entry)),
            strings: strings, stale: stale
        )
        let open = {
            page.selection = entry.id
            session.activate(entry, in: page.model)
        }
        content(info)
            .contentShape(Rectangle())
            .modifier(ClickToOpen(layout: layout, select: select, open: open))
            .modifier(EntryContextMenu(info: info, palette: palette, layout: layout) {
                EntryMenuItems(entry: entry, model: page.model, session: session) { setShowsInfo(true) }
            })
            .modifier(FileInfoPresentation(
                isPresented: Binding(get: { showsInfo }, set: { if !$0 { setShowsInfo(false) } }),
                entry: entry, location: session.location(of: page.model.folder), session: session, layout: layout
            ))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: strings.spoken(entry, summary: summary, details: session.details(entry))))
            .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
            .accessibilityAction { open() }
            .accessibilityAction(named: Text(verbatim: strings("menu.info"))) { setShowsInfo(true) }
            .accessibilityIdentifier("sourceRow-\(entry.name)")
            #if DEBUG
            .onAppear {
                FolderRowCensus.alive += 1
                FolderRowCensus.peak = max(FolderRowCensus.peak, FolderRowCensus.alive)
                if let wanted = session.showsInfoFor, entry.name.hasPrefix(wanted) {
                    session.showsInfoFor = nil
                    Task {
                        try? await Task.sleep(for: .milliseconds(600))
                        setShowsInfo(true)
                    }
                }
            }
            .onDisappear { FolderRowCensus.alive -= 1 }
            #endif
    }

    @ViewBuilder
    private func content(_ info: EntryInfo) -> some View {
        if mode == .grid {
            FolderCard(
                info: info, palette: palette, layout: layout, selected: selected, fixedHeight: fixedHeight,
                nameWidth: nameWidth, nameLines: nameLines)
        } else if layout == .phone {
            PhoneRow(
                info: info, palette: palette, fixedHeight: fixedHeight, nameWidth: nameWidth, nameLines: nameLines)
        } else {
            TableRow(
                info: info, palette: palette, layout: layout, selected: selected, fixedHeight: fixedHeight,
                nameWidth: nameWidth, nameLines: nameLines)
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
                .onAppear { if !isEditingText() { focused.wrappedValue = true } }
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
/// The marks along the rail. They follow the list, not the scrolling, so they
/// are not worked out again while it moves.
private struct RailTicks: View {
    let entries: [FolderEntry]
    let field: FolderSortField
    let scale: RailScale
    let layout: FolderLayout
    let locale: Locale

    @Environment(\.colorScheme) private var colorScheme

    private var ticks: [String] {
        var previous = ""
        return (0..<9).map { step in
            let index = Int((Double(step) / 8 * Double(entries.count - 1)).rounded())
            let text = entries.indices.contains(index)
                ? RailLabel.text(for: entries[index], field: field, scale: scale, detailed: false, locale: locale) : ""
            // The same letter or year is written once.
            if text == previous { return "" }
            previous = text
            return text
        }
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 0) {
            ForEach(Array(ticks.enumerated()), id: \.offset) { index, tick in
                if index > 0 { Spacer(minLength: 0) }
                Text(verbatim: tick)
                    .font(.system(size: 11, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(VeloxPalette.palette(for: colorScheme).dimText)
                    .lineLimit(1)
                    .fixedSize()
            }
        }
        .frame(maxHeight: .infinity)
        .padding(.trailing, layout == .phone ? 9 : 12)
    }
}

struct FolderRail: View {
    let entries: [FolderEntry]
    let field: FolderSortField
    let scale: RailScale
    let layout: FolderLayout
    let locale: Locale
    let scroll: FolderScroll
    let contentHeight: CGFloat
    let scrolling: Bool
    let label: String
    let jump: (CGFloat) -> Void

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dragging = false
    @State private var lingering = false

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    private var fraction: CGFloat { min(1, max(0, scroll.offset / max(1, contentHeight - scroll.viewport))) }

    private func text(at index: Int, detailed: Bool) -> String {
        guard entries.indices.contains(index) else { return "" }
        return RailLabel.text(for: entries[index], field: field, scale: scale, detailed: detailed, locale: locale)
    }

    private var current: String {
        text(at: Int((Double(fraction) * Double(entries.count - 1)).rounded()), detailed: true)
    }

    var body: some View {
        GeometryReader { proxy in
            let height = proxy.size.height
            ZStack(alignment: .topTrailing) {
                RailTicks(entries: entries, field: field, scale: scale, layout: layout, locale: locale)
                RoundedRectangle(cornerRadius: 2)
                    .fill(palette.lampFill)
                    .frame(width: 3, height: 26)
                    .offset(y: fraction * height - 13)
                    .padding(.trailing, 2)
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
        // The bubble stays a moment after scrolling or dragging ends.
        .task(id: scrolling || dragging) {
            if scrolling || dragging {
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
        // Outside the rail's accessibility element, so that it is one of its own.
        .overlay { bubble }
    }

    private var bubble: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topTrailing) {
                if (dragging || lingering) && !current.isEmpty {
                    Text(verbatim: current)
                        .font(.system(size: 16))
                        .foregroundStyle(palette.background)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 9)
                        .background(palette.text, in: Capsule(style: .circular))
                        .fixedSize()
                        .offset(x: -52, y: fraction * proxy.size.height - 20)
                        .transition(reduceMotion ? .opacity : .scale(scale: 0.85, anchor: .trailing).combined(with: .opacity))
                        .accessibilityIdentifier("sourceRailBubble")
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topTrailing)
        }
        .padding(.top, 6)
        .padding(.bottom, layout == .phone ? 24 : 20)
        .animation(VeloxMotion.quick, value: dragging || lingering)
        .allowsHitTesting(false)
    }
}
