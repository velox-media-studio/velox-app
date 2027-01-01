import SwiftUI
import VeloxPlayer

/// The pill at the top that says what a gesture or a key is doing.
struct PlayerHUDLayer: View {
    let page: PlayerPageState
    let top: Double
    let toastBottom: Double
    /// Set where messages go under the header instead of over the buttons.
    var toastTop: Double?
    /// A panel at the side covers this much, and a message is centred in what is left.
    var toastTrailing = 0.0

    var body: some View {
        ZStack {
            if let hud = page.hud {
                HStack(spacing: 10) {
                    Image(systemName: hud.icon).font(.system(size: 19))
                    if let level = hud.level {
                        ZStack(alignment: .leading) {
                            Capsule().fill(.white.opacity(0.2))
                            Capsule().fill(VeloxPalette.dark.lamp).frame(width: 120 * min(max(level, 0), 1))
                        }
                        .frame(width: 120, height: 5)
                        .environment(\.layoutDirection, .leftToRight)
                    }
                    Text(verbatim: hud.text).playerFont(15, weight: .semibold).monospacedDigit()
                }
                .padding(.horizontal, 18)
                .frame(minHeight: 44)
                .background(Color(hex: 0x18181C).opacity(0.82), in: Capsule())
                .padding(.top, top)
                .frame(maxHeight: .infinity, alignment: .top)
                .transition(.opacity)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("playerHUD")
            }
            if let toast = page.toast {
                Text(verbatim: toast)
                    .playerFont(14)
                    .padding(.horizontal, 18)
                    .padding(.vertical, 10)
                    .background(Color(hex: 0x18181C).opacity(0.9), in: Capsule())
                    .padding(toastTop == nil ? .bottom : .top, toastTop ?? toastBottom)
                    .frame(maxHeight: .infinity, alignment: toastTop == nil ? .bottom : .top)
                    .frame(maxWidth: .infinity)
                    .padding(.trailing, toastTrailing)
                    .transition(.opacity)
                    .accessibilityIdentifier("playerToast")
            }
            if let ripple = page.ripple {
                PlayerRippleView(ripple: ripple).id(ripple.id)
            }
        }
        .foregroundStyle(.white)
        .animation(.easeOut(duration: 0.2), value: page.hud == nil)
        .animation(.easeOut(duration: 0.2), value: page.toast)
        .allowsHitTesting(false)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }
}

/// The half circle of a double tap.
private struct PlayerRippleView: View {
    let ripple: PlayerRipple
    @State private var shown = false

    var body: some View {
        GeometryReader { geometry in
            Ellipse()
                .fill(.white.opacity(0.13))
                .frame(width: geometry.size.width * 0.84, height: geometry.size.height * 1.4)
                .position(x: ripple.forward ? geometry.size.width : 0, y: geometry.size.height / 2)
            Text(verbatim: ripple.text)
                .playerFont(17, weight: .medium)
                .position(
                    x: geometry.size.width * (ripple.forward ? 0.8 : 0.2), y: geometry.size.height / 2)
                .accessibilityIdentifier("playerRipple")
        }
        .environment(\.layoutDirection, .leftToRight)
        .opacity(shown ? 1 : 0)
        .onAppear {
            withAnimation(.easeOut(duration: 0.15)) { shown = true }
        }
    }
}

struct PlayerUnlockButton: View {
    let page: PlayerPageState
    let locale: Locale
    let bottom: Double

    var body: some View {
        Button {
            page.unlock()
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "lock.open")
                Text(verbatim: L10n.string("unlock", locale: locale, table: "Player"))
            }
            .playerFont(15, weight: .semibold)
            .foregroundStyle(.white)
            .padding(.horizontal, 22)
            .frame(minHeight: 48)
            .veloxGlassPill()
            .contentShape(Capsule())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityIdentifier("playerUnlock")
        .padding(.bottom, bottom)
        .frame(maxHeight: .infinity, alignment: .bottom)
    }
}

struct PlayerSpinner: View {
    var text: String?

    var body: some View {
        VStack(spacing: 12) {
            ProgressView()
                .controlSize(.large)
                .tint(VeloxPalette.dark.lamp)
                .playerSpinnerMark()
            if let text {
                Text(verbatim: text)
                    .playerFont(15, weight: .medium)
                    .foregroundStyle(.white)
                    .shadow(color: .black, radius: 3)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("playerLoading")
    }
}

/// The source went away. While the buffer lasts, one line at the top; it reads
/// the position, so it is a view of its own.
struct PlayerLostBanner: View {
    let model: PlayerModel
    let sourceName: String
    let top: Double
    let locale: Locale

    private var notice: PlayerLinkNotice {
        #if DEBUG
        if PlayerPageState.argumentValue("-veloxFakeLink") == "banner" { return .banner(seconds: 38) }
        #endif
        // The position is read only once the source is gone.
        guard model.connection != .ok else { return .none }
        return PlayerLinkNotice.of(
            connected: false, waiting: model.isWaitingForData, failed: model.status == .error,
            positionMs: model.position.positionMs, bufferedMs: model.position.bufferedMs)
    }

    var body: some View {
        if case .banner(let seconds) = notice {
            Text(verbatim: String(
                format: L10n.string("lost.banner", locale: locale, table: "Player"),
                PlayerInfoText.spaced(sourceName, in: locale), Int64(seconds)))
                .playerFont(14, weight: .medium)
                .foregroundStyle(.white)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
                .padding(.vertical, 9)
                .background(Color(hex: 0x18181C).opacity(0.86), in: Capsule())
                .padding(.horizontal, 70)
                .padding(.top, top)
                .frame(maxHeight: .infinity, alignment: .top)
                .allowsHitTesting(false)
                .accessibilityIdentifier("playerLostBanner")
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        }
    }
}

/// Buttons of the pages that cover the picture.
struct PlayerPageButtonStyle: ButtonStyle {
    var main = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .playerFont(15, weight: .semibold)
            .foregroundStyle(main ? VeloxPalette.lampInk : .white)
            .padding(.horizontal, 24)
            .frame(minWidth: 120, minHeight: 46)
            .background(main ? VeloxPalette.dark.lamp : .white.opacity(0.14), in: Capsule())
            .overlay(Capsule().strokeBorder(.white.opacity(main ? 0 : 0.2), lineWidth: 0.5))
            .contentShape(Capsule())
            .opacity(configuration.isPressed ? 0.7 : 1)
    }
}

/// The dark page over the picture: a title, a line and buttons in the middle.
struct PlayerNoticePage<Mark: View, Extra: View>: View {
    let title: String
    let message: String?
    var titleIdentifier = "playerErrorTitle"
    var messageIdentifier = "playerErrorMessage"
    /// What a panel covers of the page.
    var covered = EdgeInsets()
    @ViewBuilder var mark: Mark
    @ViewBuilder var extra: Extra

    var body: some View {
        ZStack {
            Color.black.opacity(0.7).ignoresSafeArea()
            ViewThatFits(in: .vertical) {
                content
                ScrollView { content }.scrollIndicators(.hidden)
            }
            .padding(.horizontal, 32)
            .padding(.vertical, 24)
            .padding(covered)
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }

    private var content: some View {
        VStack(spacing: 10) {
            mark.padding(.bottom, 4)
            Text(verbatim: title)
                .playerFont(20, weight: .semibold)
                .foregroundStyle(.white)
                .accessibilityIdentifier(titleIdentifier)
            if let message {
                Text(verbatim: message)
                    .playerFont(14)
                    .foregroundStyle(VeloxPalette.dark.secondaryText)
                    .accessibilityIdentifier(messageIdentifier)
            }
            extra
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 520)
    }
}
