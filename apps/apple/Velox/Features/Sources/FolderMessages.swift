// Pages shown instead of a listing, and the loading placeholder.
import SwiftUI

struct FolderMessage {
    enum Action: Hashable { case retry, up, showAll, switchAccount, signIn }

    var icon: String
    var title: String
    var text: String
    /// The first one is the main button.
    var actions: [Action]

    init(icon: String, title: String, text: String, actions: [Action]) {
        self.icon = icon
        self.title = title
        self.text = text
        self.actions = actions
    }

    /// Buttons that would need a screen that does not exist yet are replaced
    /// by "retry" and "up one level".
    @MainActor
    init(error: SourceError, folder: FolderRef, source: SourceItem?, session: SourcesSession) {
        let strings = session.strings
        let name = source.map(strings.sourceName) ?? ""
        let title = session.displayName(of: folder)
        let isServer = source?.kind.isMediaServer == true
        if isServer, case .addressChanged(let address) = session.serverFailures[folder.sourceId] {
            self.init(
                icon: "arrow.left.arrow.right", title: strings("msg.moved", name),
                text: strings("msg.moved.text", address), actions: [.signIn, .retry])
            return
        }
        if isServer, case .accountDisabled = session.serverFailures[folder.sourceId] {
            self.init(
                icon: "lock", title: strings("msg.disabled"), text: strings("msg.disabled.text"),
                actions: [.signIn, .retry])
            return
        }
        switch error {
        case .wrongPassword where isServer:
            self.init(
                icon: "key", title: strings("msg.signIn", name), text: strings("msg.signIn.text"),
                actions: [.signIn, .up])
        case .permissionDenied(let account):
            let text = account.map { strings("msg.denied.text", $0, title) }
                ?? strings("msg.denied.textNoAccount", title)
            // A network source can be opened with another login.
            let canSwitch = session.canSwitchAccount(source)
            self.init(
                icon: "lock", title: strings("msg.denied"), text: text,
                actions: canSwitch ? [.switchAccount, .retry, .up] : [.retry, .up])
        case .wrongPassword:
            self.init(
                icon: "key", title: strings("msg.password", name), text: strings("msg.password.text"),
                actions: [.retry, .up]
            )
        case .notFound, .sourceRemoved:
            self.init(icon: "questionmark.folder", title: strings("msg.gone"), text: strings("msg.gone.text"), actions: [.up])
        case .offline, .temporarilyUnavailable:
            self.init(icon: "icloud.slash", title: strings("msg.offline"), text: strings("msg.offline.text"), actions: [.retry])
        case .certificateChanged, .certificateUntrusted:
            self.init(
                icon: "exclamationmark.shield", title: strings("msg.certificate", name),
                text: strings("msg.certificate.text"), actions: [.retry]
            )
        default:
            self.init(
                icon: "exclamationmark.triangle", title: strings("msg.other"), text: strings("msg.other.text"),
                actions: [.retry, .up]
            )
        }
    }
}

struct FolderMessageView: View {
    let message: FolderMessage
    let strings: SourcesStrings
    let palette: VeloxPalette
    /// Extra room below, so the message sits above the middle.
    var lift: CGFloat = 0
    let perform: (FolderMessage.Action) -> Void

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(spacing: 6) {
                    Image(systemName: message.icon)
                        .font(.system(size: 32))
                        .foregroundStyle(palette.lampText)
                        .padding(.bottom, 8)
                        .accessibilityHidden(true)
                    Text(verbatim: message.title)
                        .sourceFont(20, .semibold, style: .title3)
                        .foregroundStyle(palette.text)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("sourceMessage")
                    if !message.text.isEmpty {
                        Text(verbatim: message.text)
                            .sourceFont(14)
                            .lineSpacing(5)
                            .foregroundStyle(palette.dimText)
                            .frame(maxWidth: 378)
                    }
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) { buttons }
                        VStack(spacing: 10) { buttons }
                    }
                    .padding(.top, 18)
                }
                .multilineTextAlignment(.center)
                .padding(.horizontal, 30)
                .padding(.vertical, 40)
                .padding(.bottom, lift)
                .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
        }
    }

    private var buttons: some View {
        ForEach(Array(message.actions.enumerated()), id: \.element) { index, action in
            Button {
                perform(action)
            } label: {
                Text(verbatim: title(action))
                    .sourceFont(16, .semibold, style: .headline)
                    .foregroundStyle(index == 0 ? VeloxPalette.lampInk : palette.text)
                    .padding(.horizontal, 26)
                    .frame(minHeight: 52)
                    .background(index == 0 ? palette.lamp : palette.raisedSurface, in: Capsule(style: .circular))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sourceMessage-\(action)")
        }
    }

    private func title(_ action: FolderMessage.Action) -> String {
        switch action {
        case .retry: strings("retry")
        case .up: strings("back")
        case .showAll: strings("showAll")
        case .switchAccount: strings("msg.denied.switch")
        case .signIn: strings("signInAgain")
        }
    }
}

struct FolderSkeleton: View {
    let text: String
    let palette: VeloxPalette
    let layout: FolderLayout
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var faded = false

    private let names: [CGFloat] = [0.62, 0.48, 0.70, 0.55, 0.66, 0.42, 0.58, 0.50]
    private let details: [CGFloat] = [0.30, 0.24, 0.34, 0.28, 0.20, 0.32, 0.26, 0.22]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small).tint(palette.lamp)
                    Text(verbatim: text).sourceFont(14).foregroundStyle(palette.dimText)
                }
                .padding(.horizontal, 10)
                .padding(.top, 6)
                .padding(.bottom, 10)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("sourceLoading")
                ForEach(0..<8, id: \.self) { index in
                    HStack(spacing: 12) {
                        RoundedRectangle(cornerRadius: 8)
                            .fill(palette.raisedSurface)
                            .frame(width: layout.thumbWidth, height: layout.thumbWidth * 9 / 16)
                        GeometryReader { proxy in
                            VStack(alignment: .leading, spacing: 9) {
                                bar(width: proxy.size.width * names[index], height: 13)
                                bar(width: proxy.size.width * details[index], height: 10)
                            }
                            .frame(maxHeight: .infinity)
                        }
                    }
                    .padding(.horizontal, 8)
                    .frame(height: layout.rowHeight)
                    .opacity(faded ? 0.45 : 1)
                    .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, layout == .phone ? 12 : 18)
        }
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 1.3).repeatForever(autoreverses: true)) { faded = true }
        }
    }

    private func bar(width: CGFloat, height: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: 5).fill(palette.raisedSurface).frame(width: width, height: height)
    }
}
