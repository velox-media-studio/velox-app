import SwiftUI
import VeloxPlayer
#if os(iOS)
import UIKit
#else
import AppKit
#endif

/// Temporary playback page wired to `PlayerModel`. Uses the shared single
/// `CAMetalLayer` owned by the model; closing this page only stops playback and
/// leaves the session/layer alive for the next open.
struct PlayerScreenView: View {
    let onClose: () -> Void
    @Environment(\.locale) private var locale
    @State private var model = PlayerModel.shared
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var controlsVisible = true
    @State private var hideTask: Task<Void, Never>?
    @State private var showErrorDetails = false
    @State private var copiedErrorDetail = false
    @Environment(AppModel.self) private var app: AppModel?
    /// What the source says after playback of one of its files failed.
    @State private var sourceError: SourceError?

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            PlayerSurface(host: model.layerHost)
                .ignoresSafeArea()
            // The one video layer still holds the previous film's last frame.
            if showsNothingYet { Color.black.ignoresSafeArea() }
            Color.clear
                .contentShape(Rectangle())
                .onTapGesture { showControls() }
                .ignoresSafeArea()

            if model.isDownloading {
                downloadingOverlay
            } else if showsError {
                if let playback = app?.playback, let problem = playback.problem {
                    // The file was never found, so there is no source to name.
                    sourceErrorOverlay(problem, source: "", name: model.title ?? "") { playback.retry() }
                } else if let file = model.sourceFile, let problem = sourceProblem {
                    sourceErrorOverlay(problem, file: file)
                } else {
                    errorOverlay
                }
            } else if model.status == .loading || model.status == .buffering
                || (model.isWaitingForData && model.connection != .ok) {
                loadingOverlay
            }

            bottomScrim
                .opacity(controlsActuallyHidden || showsError ? 0 : 1)
                .allowsHitTesting(false)
                .animation(.easeInOut(duration: 0.18), value: controlsVisible)
            controlsOverlay
                .opacity(controlsActuallyHidden ? 0 : 1)
                .allowsHitTesting(!controlsActuallyHidden)
                .animation(.easeInOut(duration: 0.18), value: controlsVisible)
        }
        .playerSystemChrome(statusBarHidden: systemChromeHidden)
        .onAppear {
            showControls()
        }
        .onDisappear {
            hideTask?.cancel()
            hideTask = nil
        }
        .onChange(of: model.errorInfo) { _, _ in
            showErrorDetails = false
            copiedErrorDetail = false
        }
        .task(id: brokeWhilePlaying) { await askSource() }
    }

    private var showsNothingYet: Bool {
        model.durationMs == nil && (model.status == .loading || model.status == .error)
    }

    /// A file of a source that had loaded and then failed.
    private var brokeWhilePlaying: Bool {
        model.sourceFile != nil && model.sourceFailure == nil && model.status == .error
    }

    /// The player only knows that the stream broke; the source knows why.
    private func askSource() async {
        sourceError = nil
        guard brokeWhilePlaying, let file = model.sourceFile, let client = app?.sources.client else { return }
        do {
            try await client.reconnect(source: file.sourceId)
        } catch {
            if !Task.isCancelled { sourceError = SourceError.from(error) }
        }
    }

    private var sourceProblem: PlaybackProblem? {
        if let failure = model.sourceFailure { return PlaybackProblem(SourceError(failure)) }
        return sourceError.flatMap(PlaybackProblem.init)
    }

    private var sourceStrings: SourcesStrings { SourcesStrings(locale: locale) }

    private func sourceErrorOverlay(_ problem: PlaybackProblem, file: SourceFileRequest) -> some View {
        let source = app?.sources.store.state.source(file.sourceId).map(sourceStrings.sourceName) ?? ""
        let name = file.path.split(separator: "/").last.map(String.init) ?? file.title
        return sourceErrorOverlay(problem, source: source, name: name) { model.retry() }
    }

    private func sourceErrorOverlay(
        _ problem: PlaybackProblem, source: String, name: String, retry: @escaping () -> Void
    ) -> some View {
        let strings = sourceStrings
        func line(_ line: PlaybackProblem.Line) -> String {
            switch line.argument {
            case .none: strings(line.key)
            case .sourceName: strings(line.key, source)
            case .fileName: strings(line.key, name)
            }
        }
        return VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 32))
                .foregroundStyle(.yellow)
            Text(verbatim: line(problem.title))
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(.white)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("playerErrorTitle")
            Text(verbatim: line(problem.text))
                .font(.system(size: 14))
                .foregroundStyle(.white.opacity(0.85))
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("playerErrorMessage")
            HStack(spacing: 12) {
                Button {
                    hideTask?.cancel()
                    onClose()
                } label: {
                    Text(L10n.string("player.close", locale: locale))
                        .font(.system(size: 15, weight: .semibold))
                        .padding(.horizontal, 12)
                        .frame(minHeight: 44)
                }
                .buttonStyle(.bordered)
                .tint(.white)
                .accessibilityIdentifier("playerErrorClose")
                if problem.canRetry { retryButton(retry) }
            }
        }
        .padding(24)
        .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, 24)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerError")
    }

    private func retryButton(_ retry: @escaping () -> Void) -> some View {
        Button {
            retry()
            showControls()
        } label: {
            Text(L10n.string("common.retry", locale: locale))
                .font(.system(size: 15, weight: .semibold))
                .padding(.horizontal, 18)
                .frame(minHeight: 44)
        }
        .buttonStyle(.borderedProminent)
        .accessibilityIdentifier("playerRetry")
    }

    private var showsError: Bool {
        !model.isDownloading && model.status == .error
    }

    /// The error page keeps the top bar up, so there is always a way out.
    private var controlsActuallyHidden: Bool {
        controlsHiddenForTest || (!controlsVisible && !showsError)
    }

    private var systemChromeHidden: Bool {
        #if os(iOS)
        return UIDevice.current.userInterfaceIdiom == .phone
            && verticalSizeClass == .compact
            && controlsActuallyHidden
        #else
        return false
        #endif
    }

    /// Full-width dark base behind the controls. It extends to the very bottom
    /// edge (including the home-indicator area) and fades out at its top edge.
    private var bottomScrim: some View {
        LinearGradient(
            stops: [
                .init(color: .black.opacity(0), location: 0),
                .init(color: .black.opacity(0.52), location: 0.38),
                .init(color: .black.opacity(0.86), location: 1)
            ],
            startPoint: .top,
            endPoint: .bottom
        )
        .frame(maxWidth: .infinity)
        .frame(height: 240)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        .ignoresSafeArea()
    }

    private var controlsHiddenForTest: Bool {
        #if DEBUG
        ProcessInfo.processInfo.arguments.contains("-veloxHideControls")
        #else
        false
        #endif
    }

    private var controlsKeepVisibleForTest: Bool {
        #if DEBUG
        ProcessInfo.processInfo.arguments.contains("-veloxKeepControls")
        #else
        false
        #endif
    }

    private var controlsOverlay: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                controlButton(
                    icon: "xmark",
                    label: L10n.string("player.close", locale: locale),
                    identifier: "playerClose"
                ) {
                    hideTask?.cancel()
                    onClose()
                }
                Text(verbatim: model.title ?? "")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(.white)
                    .lineLimit(1)
                    .shadow(radius: 2)
                    .accessibilityIdentifier("playerTitle")
                Spacer(minLength: 8)
                subtitleMenu
                audioMenu
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            Spacer(minLength: 0)
            // Nothing to play or seek on the error page, and these would cover it.
            if !showsError {
                TransportControls(model: model, onInteraction: { showControls() })
                    .padding(.horizontal, 16)
                    .padding(.bottom, 16)
            }
        }
    }

    private var loadingOverlay: some View {
        VStack(spacing: 12) {
            ProgressView()
                .progressViewStyle(.circular)
                .tint(.white)
                .scaleEffect(1.2)
            Text(verbatim: model.isConnecting
                ? sourceStrings("play.connecting")
                : L10n.string("player.loading", locale: locale))
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(.white)
        }
        .padding(20)
        .background(Color.black.opacity(0.55), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .accessibilityIdentifier("playerLoading")
    }

    private var downloadingOverlay: some View {
        VStack(spacing: 12) {
            ProgressView()
                .progressViewStyle(.circular)
                .tint(.white)
            Text(L10n.string("player.downloading", locale: locale))
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(.white)
            Button {
                hideTask?.cancel()
                PlayerModel.shared.cancelDownload()
                onClose()
            } label: {
                Text(L10n.string("player.cancel", locale: locale))
                    .font(.system(size: 15, weight: .semibold))
                    .padding(.horizontal, 16)
                    .frame(minHeight: 44)
            }
            .buttonStyle(.borderedProminent)
            .accessibilityIdentifier("playerCancelDownload")
        }
        .padding(20)
        .background(Color.black.opacity(0.65), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerDownloading")
    }

    private var errorOverlay: some View {
        VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 32))
                .foregroundStyle(.yellow)
            Text(L10n.string("player.error.title", locale: locale))
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(.white)
            if let info = model.errorInfo {
                Text(verbatim: errorSummary(for: info.category))
                    .font(.system(size: 14))
                    .foregroundStyle(.white.opacity(0.85))
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("playerErrorMessage")
                // A source's detail would show the address the file streams from.
                if !info.detail.isEmpty, model.sourceFile == nil {
                    DisclosureGroup(isExpanded: $showErrorDetails) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(verbatim: info.detail)
                                .font(.system(size: 12))
                                .foregroundStyle(.white.opacity(0.7))
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .accessibilityIdentifier("playerErrorDetail")
                            Button {
                                copyToPasteboard(info.detail)
                                copiedErrorDetail = true
                            } label: {
                                Text(verbatim: L10n.string(
                                    copiedErrorDetail ? "player.error.copied" : "player.error.copy",
                                    locale: locale
                                ))
                                .font(.system(size: 13, weight: .semibold))
                                .frame(minHeight: 32)
                            }
                            .buttonStyle(.bordered)
                            .accessibilityIdentifier("playerErrorCopy")
                        }
                        .padding(.top, 6)
                    } label: {
                        Text(verbatim: L10n.string("player.error.details", locale: locale))
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(.white.opacity(0.85))
                    }
                    .accessibilityIdentifier("playerErrorDetails")
                }
            }
            retryButton { model.retry() }
        }
        .padding(24)
        .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, 24)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerError")
    }

    private func errorSummary(for category: PlayerErrorCategory) -> String {
        let key: String
        switch category {
        case .fileNotFound: key = "player.error.notFound"
        case .permissionDenied: key = "player.error.permissionDenied"
        case .unsupportedFormat: key = "player.error.unsupportedFormat"
        case .damagedFile: key = "player.error.damagedFile"
        case .other: key = "player.error.other"
        }
        return L10n.string(key, locale: locale)
    }

    private func copyToPasteboard(_ text: String) {
        #if os(iOS)
        UIPasteboard.general.string = text
        #else
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }

    private var audioMenu: some View {
        let tracks = model.tracks.filter { $0.type == .audio }
        return Menu {
            ForEach(tracks) { track in
                Button {
                    model.selectAudioTrack(track.id)
                    showControls()
                } label: {
                    if model.activeAudioTrackId == track.id {
                        Label(trackLabel(track, fallbackKey: "player.audioTrack"), systemImage: "checkmark")
                    } else {
                        Text(trackLabel(track, fallbackKey: "player.audioTrack"))
                    }
                }
            }
        } label: {
            Image(systemName: "waveform")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .disabled(tracks.isEmpty)
        .accessibilityLabel(Text(L10n.string("player.audioTracks", locale: locale)))
        .accessibilityIdentifier("playerAudioMenu")
    }

    private var subtitleMenu: some View {
        let tracks = model.tracks.filter { $0.type == .subtitle }
        return Menu {
            Button {
                model.selectSubtitleTrack(nil)
                showControls()
            } label: {
                if model.activeSubtitleTrackId == nil {
                    Label(L10n.string("player.off", locale: locale), systemImage: "checkmark")
                } else {
                    Text(L10n.string("player.off", locale: locale))
                }
            }
            ForEach(tracks) { track in
                Button {
                    model.selectSubtitleTrack(track.id)
                    showControls()
                } label: {
                    if model.activeSubtitleTrackId == track.id {
                        Label(trackLabel(track, fallbackKey: "player.subtitleTrack"), systemImage: "checkmark")
                    } else {
                        Text(trackLabel(track, fallbackKey: "player.subtitleTrack"))
                    }
                }
            }
        } label: {
            Image(systemName: "captions.bubble")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .disabled(tracks.isEmpty)
        .accessibilityLabel(Text(L10n.string("player.subtitles", locale: locale)))
        .accessibilityIdentifier("playerSubtitleMenu")
    }

    private func trackLabel(_ track: PlayerTrackInfo, fallbackKey: String) -> String {
        if let title = track.title, !title.isEmpty { return title }
        if let lang = track.lang, !lang.isEmpty { return lang }
        if let codec = track.codec, !codec.isEmpty { return "\(L10n.string(fallbackKey, locale: locale)) \(track.id) · \(codec)" }
        return "\(L10n.string(fallbackKey, locale: locale)) \(track.id)"
    }

    private func controlButton(
        icon: String,
        label: String,
        identifier: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
    }

    private func showControls() {
        controlsVisible = true
        hideTask?.cancel()
        if controlsKeepVisibleForTest { return }
        hideTask = Task {
            try? await Task.sleep(for: .seconds(3))
            guard !Task.isCancelled else { return }
            await MainActor.run {
                // A finger resting on the progress bar keeps the controls up.
                if model.position.isScrubbing {
                    showControls()
                    return
                }
                withAnimation(.easeInOut(duration: 0.18)) {
                    controlsVisible = false
                }
            }
        }
    }
}

/// Transport row reads `PlayerPosition` so 250 ms updates only invalidate this
/// subtree (the progress bar and time labels), not the whole player page.
private struct TransportControls: View {
    let model: PlayerModel
    let onInteraction: () -> Void
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(spacing: 4) {
            HStack(spacing: 14) {
                Text(verbatim: VeloxFormat.clock(milliseconds: currentMilliseconds))
                    .font(.system(size: 12, weight: .medium).monospacedDigit())
                    .foregroundStyle(.white)
                    .accessibilityIdentifier("playerCurrentTime")
                ProgressScrubber(model: model, onInteraction: onInteraction)
                Text(verbatim: VeloxFormat.clock(milliseconds: model.durationMs ?? 0))
                    .font(.system(size: 12, weight: .medium).monospacedDigit())
                    .foregroundStyle(.white)
                    .accessibilityIdentifier("playerDuration")
            }
            .padding(.horizontal, 4)
            // Time runs from left to right in every language.
            .environment(\.layoutDirection, .leftToRight)

            HStack(spacing: 28) {
                transportButton(
                    icon: "gobackward.10",
                    label: L10n.string("player.rewind10", locale: locale),
                    identifier: "playerRewind10"
                ) {
                    model.skip(by: -10_000)
                    onInteraction()
                }
                Button {
                    if model.status == .ended {
                        model.play()
                    } else {
                        model.togglePlayPause()
                    }
                    onInteraction()
                } label: {
                    Image(systemName: playPauseIcon)
                        .font(.system(size: 30, weight: .semibold))
                        .foregroundStyle(.black)
                        .frame(width: 56, height: 56)
                        .background(Color.white, in: Circle())
                        .frame(width: 60, height: 60)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: playPauseLabel))
                .accessibilityIdentifier("playerPlayPause")
                transportButton(
                    icon: "goforward.10",
                    label: L10n.string("player.forward10", locale: locale),
                    identifier: "playerForward10"
                ) {
                    model.skip(by: 10_000)
                    onInteraction()
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
    }

    private var currentMilliseconds: UInt64 { model.position.shownMs }

    private var playPauseIcon: String {
        if model.status == .ended { return "arrow.counterclockwise" }
        return model.paused ? "play.fill" : "pause.fill"
    }

    private var playPauseLabel: String {
        if model.status == .ended { return L10n.string("player.replay", locale: locale) }
        return model.paused
            ? L10n.string("player.play", locale: locale)
            : L10n.string("player.pause", locale: locale)
    }

    private func transportButton(icon: String, label: String, identifier: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 23, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 48, height: 48)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
    }
}

/// The progress bar. It is not a system slider: when something takes the drag
/// away from one, it never reports the end, and the time stays where it was left.
private struct ProgressScrubber: View {
    let model: PlayerModel
    let onInteraction: () -> Void
    @Environment(\.locale) private var locale
    /// True while a finger is on the bar. SwiftUI puts it back however the
    /// gesture stops, also when it reports no end.
    @GestureState private var isTouching = false

    /// Room at either end for the knob, which is this big at its largest.
    private let inset: CGFloat = 9

    var body: some View {
        let duration = model.durationMs ?? 0
        let isDragging = model.position.isScrubbing
        let played = share(model.position.shownMs, of: duration)
        let buffered = share(model.position.bufferedMs ?? 0, of: duration)
        GeometryReader { geometry in
            let width = geometry.size.width
            let length = max(width - inset * 2, 0)
            let thickness: CGFloat = isDragging ? 8 : 4
            let knob: CGFloat = isDragging ? inset * 2 : 12
            ZStack(alignment: .leading) {
                ZStack(alignment: .leading) {
                    Color.white.opacity(0.25)
                    Color.white.opacity(0.3).frame(width: length * buffered)
                    Color.white.frame(width: length * played)
                }
                .frame(width: length, height: thickness)
                .clipShape(Capsule())
                .offset(x: inset)
                Circle()
                    .fill(.white)
                    .frame(width: knob, height: knob)
                    .shadow(color: .black.opacity(0.35), radius: 2)
                    .offset(x: inset + length * played - knob / 2)
                    .opacity(duration > 0 ? 1 : 0)
            }
            .frame(width: width, height: geometry.size.height, alignment: .leading)
            .contentShape(Rectangle())
            .animation(.easeOut(duration: 0.12), value: isDragging)
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($isTouching) { _, touching, _ in touching = true }
                    .onChanged { drag in
                        model.scrubMoved(to: Scrub.fraction(atX: drag.location.x, width: width, inset: inset))
                    }
                    .onEnded { drag in
                        model.scrubEnded(at: Scrub.fraction(atX: drag.location.x, width: width, inset: inset))
                        onInteraction()
                    }
            )
        }
        .frame(height: 44)
        .disabled(duration == 0)
        .onChange(of: isTouching) { _, touching in
            if !touching { model.scrubCancelled() }
            onInteraction()
        }
        .onDisappear { model.scrubCancelled() }
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: L10n.string("player.progress", locale: locale)))
        .accessibilityValue(Text(verbatim: String(
            format: L10n.template("player.progressValue", locale: locale),
            VeloxFormat.clock(milliseconds: model.position.shownMs),
            VeloxFormat.clock(milliseconds: duration))))
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: model.skip(by: 10_000)
            case .decrement: model.skip(by: -10_000)
            @unknown default: break
            }
            onInteraction()
        }
        .accessibilityIdentifier("playerProgress")
    }

    private func share(_ milliseconds: UInt64, of duration: UInt64) -> CGFloat {
        duration == 0 ? 0 : min(CGFloat(milliseconds) / CGFloat(duration), 1)
    }
}

private extension View {
    /// Hides the bottom home indicator at all times, and hides the status bar
    /// only when requested (iPhone landscape playback with controls collapsed).
    @ViewBuilder
    func playerSystemChrome(statusBarHidden: Bool) -> some View {
        #if os(iOS)
        self
            .statusBarHidden(statusBarHidden)
            .persistentSystemOverlays(.hidden)
        #else
        self
        #endif
    }
}
