import SwiftUI
import VeloxPlayer
@preconcurrency import VeloxCoreBindings

extension PlayerPageState {
    /// From a button or a key: does it and says what happened.
    func pressLoop(_ model: PlayerModel, _ press: LoopPress, locale: Locale) {
        model.pressLoop(press) { [weak self] outcome in
            func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }
            switch outcome {
            case .setA(let ms):
                self?.say(String(format: text("loop.saidA"), VeloxFormat.clock(milliseconds: ms)))
            case .looping: self?.say(text("loop.looping"))
            case .cleared: self?.say(text("loop.cleared"))
            case .tooClose: self?.say(text("loop.tooClose"))
            case .unavailable: break
            }
        }
    }

    func stepFrame(_ model: PlayerModel, backward: Bool, locale: Locale) {
        guard model.stepFrame(backward: backward) else { return }
        flash(PlayerHUD(
            icon: backward ? "backward.frame.fill" : "forward.frame.fill",
            text: L10n.string(backward ? "frame.previous" : "frame.next", locale: locale, table: "Player")))
    }
}

/// Under the speed: single frames and the A-B loop, then for a list the sleep
/// timer and what happens at the end.
struct PlayerAdjustSections: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        card {
            row(text("frame.title")) {
                frameButton(backward: true)
                frameButton(backward: false)
            }
            Rectangle().fill(.white.opacity(0.10)).frame(height: 0.5).padding(.leading, 14)
            row(text("loop.title")) {
                let a = model.loopStartMs
                let b = model.loopEndMs
                pill(point("A", at: a, unset: "loop.setA"), lit: a != nil, identifier: "playerLoopA") {
                    page.pressLoop(model, .a, locale: locale)
                }
                .disabled(!model.canLoop)
                pill(point("B", at: b, unset: "loop.setB"), lit: b != nil, identifier: "playerLoopB") {
                    page.pressLoop(model, .b, locale: locale)
                }
                .disabled(!model.canLoop)
                if a != nil || b != nil {
                    clearButton
                }
            }
        }
        .padding(.top, 8)
        if model.queue != nil {
            PlayerListEndSections(model: model, locale: locale)
        }
    }

    private func point(_ name: String, at milliseconds: UInt64?, unset: String) -> String {
        milliseconds.map { "\(name) \(VeloxFormat.clock(milliseconds: $0))" } ?? text(unset)
    }

    private func frameButton(backward: Bool) -> some View {
        pill(
            text(backward ? "frame.previous" : "frame.next"), lit: false,
            identifier: backward ? "playerPreviousFrame" : "playerNextFrame"
        ) {
            page.stepFrame(model, backward: backward, locale: locale)
        }
        .buttonRepeatBehavior(.enabled)
        .disabled(backward ? !model.canLoop : !model.canStepForward)
    }

    private var clearButton: some View {
        Button {
            page.pressLoop(model, .clear, locale: locale)
        } label: {
            Image(systemName: "xmark")
                .font(.system(size: 13, weight: .semibold))
                .frame(width: 36, height: 36)
                .background(.white.opacity(0.11), in: Circle())
                .frame(width: 44, height: 44)
                .contentShape(Circle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityLabel(Text(verbatim: text("loop.clear")))
        .accessibilityIdentifier("playerLoopClear")
    }

    /// The buttons go under the name when the two do not fit side by side.
    private func row<Buttons: View>(_ title: String, @ViewBuilder buttons: () -> Buttons) -> some View {
        let name = Text(verbatim: title).playerFont(14)
        let group = buttons()
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                name.fixedSize()
                Spacer(minLength: 8)
                group
            }
            VStack(alignment: .leading, spacing: 2) {
                name.padding(.top, 8)
                FlowLayout(spacing: 6) { group }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .padding(.vertical, 4)
    }

    private func pill(
        _ title: String, lit: Bool, identifier: String, action: @escaping () -> Void
    ) -> some View {
        PlayerPill(title: title, lit: lit, identifier: identifier, action: action)
    }

    private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(spacing: 0, content: content)
            .background(.white.opacity(0.07))
            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }
}

/// A capsule button of the panel, 44 points to the touch.
private struct PlayerPill: View {
    let title: String
    let lit: Bool
    let identifier: String
    let action: () -> Void
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            Text(verbatim: title)
                .playerFont(14, weight: .medium)
                .monospacedDigit()
                .multilineTextAlignment(.center)
                .foregroundStyle(lit ? Color(hex: 0x17181B) : VeloxPalette.dark.text)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .frame(minWidth: 46, minHeight: 36)
                .background(lit ? VeloxPalette.dark.text : .white.opacity(0.11), in: Capsule())
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .opacity(isEnabled ? 1 : 0.4)
        .accessibilityAddTraits(lit ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }
}

/// The sleep timer and what happens at the end. Only a list has them.
private struct PlayerListEndSections: View {
    let model: PlayerModel
    let locale: Locale

    private static let minutes: [UInt32] = [15, 30, 60]

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    private var isEpisode: Bool {
        if case .episode = model.currentItem?.kind { true } else { false }
    }

    var body: some View {
        let timer = model.queue?.sleepTimer ?? .off
        ViewThatFits(in: .horizontal) {
            HStack {
                heading(text("sleep.title")).fixedSize()
                Spacer(minLength: 8)
                remaining(timer)
            }
            VStack(alignment: .leading, spacing: 2) {
                heading(text("sleep.title"))
                remaining(timer)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 6)
        .padding(.top, 8)
        // Time passing sends no state. This lives only while the panel is up.
        .task(id: counting(timer)) {
            while counting(timer), !Task.isCancelled {
                model.refreshSleepRemaining()
                try? await Task.sleep(for: .seconds(1))
            }
        }
        FlowLayout(spacing: 6) {
            PlayerPill(title: text("sleep.off"), lit: timer == .off, identifier: "playerSleep-off") {
                model.setSleepTimer(.off)
            }
            ForEach(Self.minutes, id: \.self) { minutes in
                PlayerPill(
                    title: String(format: text("sleep.minutes"), String(minutes)),
                    lit: timer == .minutes(minutes: minutes), identifier: "playerSleep-\(minutes)"
                ) {
                    model.setSleepTimer(.minutes(minutes: minutes))
                }
            }
            PlayerPill(
                title: text(isEpisode ? "sleep.endOfEpisode" : "sleep.endOfItem"),
                lit: timer == .endOfItem, identifier: "playerSleep-end"
            ) {
                model.setSleepTimer(.endOfItem)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        heading(text("after.title"))
            .padding(.horizontal, 6)
            .padding(.top, 8)
        after
    }

    private var after: some View {
        let choices: [(FfiAfterPlayback, String, String)] = [
            (.next, text(isEpisode ? "after.nextEpisode" : "after.next"), "playerAfter-next"),
            (.pause, text("after.pause"), "playerAfter-pause"),
            (.close, text("after.close"), "playerAfter-close"),
        ]
        let selected = choices.firstIndex { $0.0 == model.queue?.afterPlayback } ?? 0
        return ViewThatFits(in: .horizontal) {
            PlayerSegments(titles: choices.map(\.1), identifiers: choices.map(\.2), selected: selected) {
                model.setAfterPlayback(choices[$0].0)
            }
            // Long words or large text: each on a capsule of its own, wrapping.
            FlowLayout(spacing: 6) {
                ForEach(Array(choices.enumerated()), id: \.offset) { index, choice in
                    PlayerPill(title: choice.1, lit: index == selected, identifier: choice.2) {
                        model.setAfterPlayback(choice.0)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func counting(_ timer: FfiSleepTimer) -> Bool {
        if case .minutes = timer { true } else { false }
    }

    @ViewBuilder private func remaining(_ timer: FfiSleepTimer) -> some View {
        if counting(timer), let left = model.queue?.sleepRemainingMs {
            // Up, so that it shows 15:00 when just set and never 0:00 while running.
            Text(verbatim: String(
                format: text("sleep.left"), VeloxFormat.clock(seconds: (left + 999) / 1000)))
                .playerFont(13, weight: .semibold)
                .monospacedDigit()
                .foregroundStyle(VeloxPalette.dark.lampText)
                .fixedSize()
                .accessibilityIdentifier("playerSleepLeft")
        }
    }

    private func heading(_ title: String) -> some View {
        Text(verbatim: title)
            .playerFont(13, weight: .semibold)
            .foregroundStyle(VeloxPalette.dark.dimText)
    }
}
