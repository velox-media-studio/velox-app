import SwiftUI
import VeloxPlayer

/// Where the spinner on screen is, for the line that goes beside it.
struct PlayerSpinnerAnchor: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }

    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) {
        value = value ?? nextValue()
    }
}

extension View {
    func playerSpinnerMark() -> some View {
        anchorPreference(key: PlayerSpinnerAnchor.self, value: .bounds) { $0 }
    }
}

/// "Buffering at 320 KB/s" beside the spinner, once a file from the network has
/// been waited for long enough. Reads the speed only while waiting.
struct PlayerNetworkLine: View {
    let model: PlayerModel
    let page: PlayerPageState
    let spinner: Anchor<CGRect>?
    /// Under the spinner, on a phone held upright; over it otherwise.
    let below: Bool
    /// The source is gone, which has a screen of its own.
    let stalled: Bool
    let locale: Locale

    @State private var speed: String?
    @State private var meter = PlayerSpeedMeter()
    /// Counts the waits, so that a late answer is not taken for the next one.
    @State private var wait = 0
    /// A read not answered yet: a busy player queue is not to fill up with more.
    @State private var asking = false
    @ScaledMetric(relativeTo: .footnote) private var height: CGFloat = 18

    private struct Key: Equatable {
        var waiting: Bool
        var item: String?
    }

    private var fake: Double? {
        #if DEBUG
        PlayerPageState.argumentValue("-veloxFakeNet").flatMap(Double.init)
        #else
        nil
        #endif
    }

    private var waiting: Bool {
        if fake != nil { return model.durationMs != nil }
        // The network first: waiting for data changes with every seek.
        return !stalled && model.playsOverNetwork && !model.isDownloading && model.status != .error
            && model.isWaitingForData
    }

    var body: some View {
        GeometryReader { proxy in
            if let speed, let spinner {
                let frame = proxy[spinner]
                Text(verbatim: String(
                    format: L10n.string("net.buffering", locale: locale, table: "Player"), speed))
                    .playerFont(13)
                    .monospacedDigit()
                    .foregroundStyle(.white)
                    .padding(.horizontal, 10)
                    .frame(minHeight: height)
                    .background(.black.opacity(0.65), in: RoundedRectangle(cornerRadius: 9))
                    .fixedSize()
                    .position(
                        x: frame.midX,
                        y: below ? frame.maxY + 4 + height / 2 : frame.minY - 14 - height / 2)
                    .accessibilityIdentifier("playerNetwork")
                    .transition(.opacity)
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .allowsHitTesting(false)
        .animation(.easeInOut(duration: 0.2), value: speed == nil)
        .task(id: Key(waiting: waiting, item: model.queue?.currentKey ?? model.currentURL?.path)) {
            await watch(waiting)
        }
        .onChange(of: speed == nil) { _, silent in
            page.sayingNetwork = !silent
            // Said once as it comes up, not with every new number.
            if !silent {
                AccessibilityNotification.Announcement(
                    L10n.string("net.announce", locale: locale, table: "Player")).post()
            }
        }
    }

    private func watch(_ waiting: Bool) async {
        wait += 1
        speed = nil
        meter = PlayerSpeedMeter()
        guard waiting else { return }
        if let fake {
            speed = PlayerBuffering.speed(fake)
            return
        }
        let this = wait
        let started = ProcessInfo.processInfo.systemUptime
        // Read often, to see when the total steps; said once a second.
        var due = PlayerBuffering.delay
        while !Task.isCancelled {
            if !asking {
                asking = true
                model.readSourceBytes { bytes in
                    asking = false
                    guard this == wait, let bytes else { return }
                    meter.add(bytes: bytes, at: ProcessInfo.processInfo.systemUptime)
                }
            }
            try? await Task.sleep(for: .milliseconds(100))
            let waited = ProcessInfo.processInfo.systemUptime - started
            guard !Task.isCancelled, PlayerBuffering.says(network: true, waiting: true, waited: waited),
                  waited >= due
            else { continue }
            due += 1
            speed = PlayerBuffering.speed(meter.bytesPerSecond ?? 0)
            #if DEBUG
            // Read by the test on a throttled link.
            if ProcessInfo.processInfo.environment["VELOX_LOG_NET"] != nil {
                print("NETLINE \(speed ?? "") after \(String(format: "%.1f", waited)) s")
            }
            #endif
        }
    }
}
