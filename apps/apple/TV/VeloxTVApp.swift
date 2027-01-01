#if os(tvOS)
import SwiftUI

@main
struct VeloxTVApp: App {
    @StateObject private var engine = TVPlayerEngine()

    var body: some Scene {
        WindowGroup {
            TVShellRootView(engine: engine)
                .onOpenURL { url in
                    engine.openURL(url)
                }
        }
    }
}

private struct TVShellRootView: View {
    @ObservedObject var engine: TVPlayerEngine
    @FocusState private var isSurfaceFocused: Bool

    var body: some View {
        ZStack {
            // Hardware CAMetalLayer driven by libmpv (`vo=gpu-next`, MoltenVK HDR).
            TVMetalSurfaceRepresentable(host: engine.layerHost)
                .ignoresSafeArea()

            VStack {
                HStack(spacing: 12) {
                    Text(engine.title)
                        .font(.headline)
                        .lineLimit(1)
                    Spacer()
                    Text(engine.hdrBadgeLabel)
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(.ultraThinMaterial, in: Capsule())
                    if let fps = engine.fps, fps > 0 {
                        Text(String(format: "%.2f Hz", fps))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 48)
                .padding(.top, 36)

                Spacer()

                if !engine.isActivePlayback {
                    VStack(spacing: 14) {
                        Text("Velox")
                            .font(.largeTitle)
                            .bold()
                        Text("Apple TV · libmpv vo=gpu-next · MoltenVK HDR & AVDisplayCriteria")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        if let error = engine.errorMessage {
                            Text(error)
                                .font(.footnote)
                                .foregroundStyle(.red)
                                .multilineTextAlignment(.center)
                                .padding(.horizontal, 48)
                        }
                    }
                    Spacer()
                }
            }
        }
        .background(Color.black.ignoresSafeArea())
        .focusable()
        .focused($isSurfaceFocused)
        .onAppear {
            isSurfaceFocused = true
            openLaunchArgumentIfPresent()
        }
        .onDisappear {
            engine.shutdown()
        }
        .onPlayPauseCommand {
            engine.togglePlayPause()
        }
        .onMoveCommand { direction in
            switch direction {
            case .left:
                engine.seekRelative(deltaMs: -10_000)
            case .right:
                engine.seekRelative(deltaMs: 10_000)
            default:
                break
            }
        }
        .onExitCommand {
            if engine.isActivePlayback {
                engine.stop()
            }
        }
    }

    private func openLaunchArgumentIfPresent() {
        let args = ProcessInfo.processInfo.arguments.dropFirst()
        guard let candidate = args.first(where: { !$0.hasPrefix("-") }) else { return }
        if let url = URL(string: candidate), url.scheme != nil {
            engine.openURL(url)
        } else {
            engine.openPath(candidate)
        }
    }
}
#endif
