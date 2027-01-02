import SwiftUI
import VeloxPlayer
@preconcurrency import VeloxCoreBindings
#if os(iOS)
import UIKit
#else
import AppKit
#endif

extension PlayerModel {
    var hasList: Bool { PlaylistRules.hasList(total: Int(queue?.total ?? 0)) }

    var playsEpisode: Bool {
        if let currentItem {
            if case .episode = currentItem.kind { return true }
            return false
        }
        if case .episode = openRequest?.target { return true }
        return false
    }

    /// "Next episode" or "Next".
    func nextTitle(_ locale: Locale) -> String {
        L10n.string(PlaylistRules.nextKey(isEpisode: playsEpisode), locale: locale, table: "Player")
    }

    var listSections: [PlaylistSection] {
        PlaylistRules.sections(total: Int(queue?.total ?? 0), hasChapters: !chapters.isEmpty)
    }
}

private extension PlaylistItem {
    init(_ item: FfiQueueItem) {
        self.init(
            kind: Kind(item.kind), durationMs: item.durationMs, watched: item.watched,
            picksOnly: item.playsOnItsOwn == .never)
    }
}

private extension PlaylistItem.Kind {
    init(_ kind: FfiQueueItemKind) {
        switch kind {
        case .movie(let title, let part): self = .movie(title: title, part: part)
        case .episode(_, let season, let number, let end, let title):
            self = .episode(season: season, number: number, end: end, title: title)
        case .file(let name): self = .file(name: name)
        }
    }
}

/// The playlist half of the panel. A `List`, so that a long one is built as it
/// scrolls and rows are rearranged by the system.
struct PlayerPlaylist<Top: View>: View {
    let model: PlayerModel
    let locale: Locale
    @ViewBuilder var top: Top

    /// Kept apart from what is drawn: a press changes nothing on screen.
    private final class Press {
        var key: String?
        var visible: Set<String> = []
    }

    @State private var order = PlaylistOrder()
    @State private var press = Press()
    @State private var scrolled = false

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        let _ = PlayerDrawCount.note("playlist")
        let items = model.queueItems
        let keys = items.map(\.key)
        let shown = arranged(items, keys)
        let severalSeasons = PlaylistRules.spansSeasons(items.lazy.map { PlaylistItem.Kind($0.kind) })
        let playing = model.queue?.currentKey
        let draggable = PlaylistRules.canDrag(count: items.count)
        ScrollViewReader { proxy in
            List {
                Group {
                    top
                    modes
                    Text(verbatim: PlaylistRules.note(source, count: items.count, text: text))
                        .playerFont(12)
                        .foregroundStyle(VeloxPalette.dark.dimText)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 6)
                        .accessibilityIdentifier("playerListNote")
                }
                .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                ForEach(shown, id: \.key) { item in
                    row(
                        item, severalSeasons: severalSeasons, playing: item.key == playing, draggable: draggable,
                        keys: keys
                    )
                    // Inside the list's own modifiers, which it would hide.
                    .onScrollVisibilityChange(threshold: 0.9) { visible in
                        if visible { press.visible.insert(item.key) } else { press.visible.remove(item.key) }
                    }
                    .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                    .listRowBackground(card(first: item.key == shown.first?.key, last: item.key == shown.last?.key))
                    .listRowSeparator(.hidden)
                }
                .onMove(perform: draggable ? { move(keys, from: $0, to: $1) } : nil)
            }
            .listStyle(.plain)
            // Padding of the list itself: touching the safe area, the system would
            // stretch it under the panel's edge.
            .padding(.horizontal, 14)
            .contentMargins(.bottom, 14, for: .scrollContent)
            .scrollContentBackground(.hidden)
            .scrollIndicators(.hidden)
            .environment(\.defaultMinListRowHeight, 1)
            #if os(iOS)
            // The system's lines at the right, which lift a row at once.
            .environment(\.editMode, .constant(draggable ? .active : .inactive))
            #endif
            .background(PressProbe { press.key = model.queue?.currentKey })
            .onChange(of: keys) { _, keys in order.follow(keys) }
            .onChange(of: items.isEmpty, initial: true) { _, empty in
                guard !empty, !scrolled, let playing = model.queue?.currentKey else { return }
                scrolled = true
                // The first two show from the top, with what stands above them.
                guard !keys.prefix(2).contains(playing) else { return }
                // After the rows are laid out.
                DispatchQueue.main.async { proxy.scrollTo(playing, anchor: UnitPoint(x: 0.5, y: 0.35)) }
            }
            .onChange(of: playing) { _, playing in
                guard let playing, !press.visible.contains(playing) else { return }
                withAnimation { proxy.scrollTo(playing, anchor: UnitPoint(x: 0.5, y: 0.35)) }
            }
        }
        // Watch marks and progress are worked out at the call.
        .onAppear { model.refreshQueue() }
    }

    private func arranged(_ items: [FfiQueueItem], _ keys: [String]) -> [FfiQueueItem] {
        let wanted = order.shown(keys)
        guard wanted != keys else { return items }
        let byKey = Dictionary(items.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        return wanted.compactMap { byKey[$0] }
    }

    private var source: PlaylistRules.Source {
        switch model.openRequest?.target {
        case .file: .folder
        case .episode: .show
        default: .film
        }
    }

    private func move(_ keys: [String], from: IndexSet, to: Int) {
        defer { press.key = nil }
        guard let first = from.first,
              let move = order.move(
                keys, from: first, to: to, pressed: press.key, playing: model.queue?.currentKey)
        else { return }
        model.moveQueueItem(move.key, to: move.index) { moved in
            if !moved { order.failed() }
        }
    }

    // MARK: - Order of playing

    private var modes: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { modeButtons }
            VStack(alignment: .leading, spacing: 0) { modeButtons }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var modeButtons: some View {
        mode(.repeatOne, "repeatOne")
        mode(.repeatAll, "repeatAll")
        mode(.shuffle, "shuffle")
    }

    private func mode(_ mode: FfiQueueMode, _ name: String) -> some View {
        let chosen = model.queue?.mode == mode
        return Button {
            model.setQueueMode(chosen ? .sequential : mode)
        } label: {
            Text(verbatim: text("list." + name))
                .playerFont(13, weight: chosen ? .semibold : .medium)
                .lineLimit(1)
                .fixedSize()
                .foregroundStyle(chosen ? Color(hex: 0x17181B) : VeloxPalette.dark.text)
                .padding(.horizontal, 12)
                .frame(minHeight: 32)
                .background(chosen ? VeloxPalette.dark.text : .white.opacity(0.11), in: Capsule())
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityAddTraits(chosen ? .isSelected : [])
        .accessibilityIdentifier("playerQueueMode-" + name)
    }

    // MARK: - Rows

    private func rowEnd(_ draggable: Bool) -> Double {
        draggable ? 4 : 14
    }

    private func card(first: Bool, last: Bool) -> some View {
        UnevenRoundedRectangle(
            topLeadingRadius: first ? 20 : 0, bottomLeadingRadius: last ? 20 : 0,
            bottomTrailingRadius: last ? 20 : 0, topTrailingRadius: first ? 20 : 0, style: .continuous)
            .fill(.white.opacity(0.07))
    }

    private func row(
        _ item: FfiQueueItem, severalSeasons: Bool, playing: Bool, draggable: Bool, keys: [String]
    ) -> some View {
        let words = PlaylistItem(item)
        let title = PlaylistRules.title(words.kind, text: text)
        let detail = PlaylistRules.detail(words, severalSeasons: severalSeasons, text: text) {
            VeloxFormat.durationText(milliseconds: $0, locale: locale)
        }
        let file = if case .file = words.kind { true } else { false }
        let spoken = [title, detail, item.sourceAvailable ? "" : text("list.offline")]
            .filter { !$0.isEmpty }.joined(separator: text("comma"))
        return HStack(spacing: 0) {
            Button {
                if !playing { model.jump(to: item.key) }
            } label: {
                HStack(spacing: 10) {
                    if playing { PlayingBars(moving: !model.paused) }
                    VStack(alignment: .leading, spacing: 1) {
                        Group {
                            if file {
                                FittedFileName(name: title, size: 15)
                            } else {
                                Text(verbatim: title).playerFont(15, weight: .medium).lineLimit(2)
                            }
                        }
                        .foregroundStyle(playing ? VeloxPalette.dark.lampText : VeloxPalette.dark.text)
                        if !detail.isEmpty {
                            Text(verbatim: detail).playerFont(12).foregroundStyle(VeloxPalette.dark.dimText)
                        }
                    }
                    .multilineTextAlignment(.leading)
                    Spacer(minLength: 4)
                    if !item.sourceAvailable {
                        HStack(spacing: 4) {
                            Image(systemName: "icloud.slash")
                            Text(verbatim: text("list.offline"))
                        }
                        .playerFont(12)
                        .foregroundStyle(VeloxPalette.dark.dimText)
                        .fixedSize()
                    }
                }
                .padding(.leading, 14)
                .padding(.trailing, rowEnd(draggable))
                .padding(.vertical, 6)
                .frame(minHeight: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .contextMenu {
                Button(text("list.remove"), systemImage: "minus.circle", role: .destructive) {
                    model.removeQueueItem(item.key)
                }
            }
            #if DEBUG && os(iOS)
            // With animations on, XCTest waits a minute for the row's long-press
            // menu to settle, once when it opens and again when it closes. A
            // test that only needs the menu turns them off.
            .onAppear {
                if ProcessInfo.processInfo.arguments.contains("-stillAnimations") {
                    UIView.setAnimationsEnabled(false)
                }
            }
            #endif
            .accessibilityLabel(Text(verbatim: spoken))
            .accessibilityAddTraits(playing ? .isSelected : [])
            .accessibilityIdentifier("playerListItem")
            .accessibilityActions {
                if draggable, let index = order.shown(keys).firstIndex(of: item.key) {
                    if index > 0 {
                        Button(text("list.moveUp")) { move(keys, from: [index], to: index - 1) }
                    }
                    if index + 1 < keys.count {
                        Button(text("list.moveDown")) { move(keys, from: [index], to: index + 2) }
                    }
                }
                Button(text("list.remove")) { model.removeQueueItem(item.key) }
            }
            #if os(macOS)
            if draggable {
                // Outside the button, so that holding it lifts the row.
                Image(systemName: "equal")
                    .font(.system(size: 17))
                    .foregroundStyle(VeloxPalette.dark.dimText)
                    .frame(width: 44)
                    .frame(maxHeight: .infinity)
                    .contentShape(Rectangle())
                    .accessibilityHidden(true)
            }
            #endif
        }
    }
}

/// Three small bars beside the item that plays. Still with reduced motion.
private struct PlayingBars: View {
    let moving: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !moving || reduceMotion)) { context in
            let time = context.date.timeIntervalSinceReferenceDate
            HStack(alignment: .bottom, spacing: 2.5) {
                ForEach(0..<3, id: \.self) { bar in
                    let height = moving && !reduceMotion
                        ? 9 + 5 * sin(time * 7 + Double(bar) * 2.1) : 14
                    Capsule().fill(VeloxPalette.dark.lamp).frame(width: 3, height: height)
                }
            }
            .frame(height: 14, alignment: .bottom)
        }
        .accessibilityHidden(true)
    }
}

/// Reports a finger or the mouse button going down over the list, and takes
/// nothing from it: the system's drag says nothing about when it began.
private struct PressProbe {
    let pressed: @MainActor () -> Void
}

#if os(iOS)
extension PressProbe: UIViewRepresentable {
    final class Probe: UIView {
        var pressed: (@MainActor () -> Void)?

        override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
            if event?.type == .touches, bounds.contains(point) { pressed?() }
            return false
        }
    }

    func makeUIView(context: Context) -> Probe { Probe() }
    func updateUIView(_ view: Probe, context: Context) { view.pressed = pressed }
}
#else
extension PressProbe: NSViewRepresentable {
    final class Probe: NSView {
        var pressed: (@MainActor () -> Void)?

        override func hitTest(_ point: NSPoint) -> NSView? {
            if NSApp.currentEvent?.type == .leftMouseDown, frame.contains(point) { pressed?() }
            return nil
        }
    }

    func makeNSView(context: Context) -> Probe { Probe() }
    func updateNSView(_ view: Probe, context: Context) { view.pressed = pressed }
}
#endif
