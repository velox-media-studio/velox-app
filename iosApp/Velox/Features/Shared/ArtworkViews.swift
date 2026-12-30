import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The app's one picture pipeline and what has been worked out from pictures.
enum Artwork {
    static let pipeline: ArtworkPipeline<CGImage> = makePipeline()
    static let facts = ArtworkFacts()

    private static var observers: [Any] = []

    private static func makePipeline() -> ArtworkPipeline<CGImage> {
        #if os(iOS)
        let megabytes = UIDevice.current.userInterfaceIdiom == .phone ? 96 : 192
        #else
        let megabytes = 192
        #endif
        let pipeline = ArtworkPipeline<CGImage>(
            memoryLimit: megabytes * 1024 * 1024,
            decode: { await ArtworkDecoding.decode($0, width: $1) }
        )
        observeMemory(pipeline)
        return pipeline
    }

    private static func observeMemory(_ pipeline: ArtworkPipeline<CGImage>) {
        func observe(_ name: Notification.Name, _ action: @escaping @MainActor () -> Void) {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated(action)
            })
        }
        #if os(iOS)
        observe(UIApplication.didReceiveMemoryWarningNotification) {
            pipeline.clearMemory()
            facts.clear()
        }
        observe(UIApplication.didEnterBackgroundNotification) { pipeline.setForeground(false) }
        observe(UIApplication.willEnterForegroundNotification) { pipeline.setForeground(true) }
        #else
        observe(NSApplication.didHideNotification) { pipeline.setForeground(false) }
        observe(NSApplication.didUnhideNotification) { pipeline.setForeground(true) }
        // A Mac has no memory warning; the system's pressure events stand in.
        let pressure = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: .main)
        pressure.setEventHandler {
            MainActor.assumeIsolated {
                pipeline.clearMemory()
                facts.clear()
            }
        }
        pressure.resume()
        observers.append(pressure)
        #endif
    }

    /// Nil once the picture is known not to be had, so that a page can use its
    /// layout without it.
    static func present(_ ref: ImageRef?, unless gone: Set<ImageRef> = []) -> ImageRef? {
        guard let ref, !gone.contains(ref) else { return nil }
        if case .core(let id) = ref, pipeline.source == nil || pipeline.refusal(id) != nil { return nil }
        return ref
    }
}

// MARK: - Drawing a core picture

enum ArtworkPhase {
    case image(CGImage)
    case loading
    case failed
}

/// Follows one picture of the core for as long as it is on screen. A picture
/// already in memory is drawn in the first frame; another fades in.
struct CoreArtwork<Content: View>: View {
    let request: ArtworkRequest
    @ViewBuilder let content: (ArtworkPhase) -> Content
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var arrived: (id: UInt64, image: CGImage)?
    @State private var failed: UInt64?

    var body: some View {
        content(phase)
            .task(id: request) { await follow() }
            #if DEBUG && os(iOS)
            .background {
                if PictureStress.isRunning, case .loading = phase { BlankMark() }
            }
            #endif
    }

    private var shown: CGImage? {
        Artwork.pipeline.cached(request)
            ?? (arrived?.id == request.imageId ? arrived?.image : nil)
            ?? Artwork.pipeline.placeholder(request)
    }

    private var phase: ArtworkPhase {
        if let shown { return .image(shown) }
        if failed == request.imageId || Artwork.present(.core(request.imageId)) == nil { return .failed }
        return .loading
    }

    private func follow() async {
        guard Artwork.pipeline.cached(request) == nil else { return }
        let id = request.imageId
        for await state in Artwork.pipeline.states(request) {
            switch state {
            case .ready(let image):
                // Fade only over an empty place, not over a smaller copy.
                let fade = shown == nil && !reduceMotion
                withAnimation(fade ? .easeOut(duration: 0.2) : nil) {
                    arrived = (id, image)
                    failed = nil
                }
            case .failed:
                failed = id
            }
        }
    }
}

extension View {
    /// Keeps asking for a picture a page's layout depends on, and lists it in
    /// `gone` while it cannot be had.
    func followArtwork(_ ref: ImageRef?, pixels: Double, gone: Binding<Set<ImageRef>>) -> some View {
        task(id: ref.map { FollowedArtwork(ref: $0, width: ArtworkRequest.width(for: pixels)) }) {
            guard let ref, case .core(let id) = ref else { return }
            for await state in Artwork.pipeline.states(ArtworkRequest(imageId: id, pixels: pixels)) {
                switch state {
                case .ready: gone.wrappedValue.remove(ref)
                case .failed: gone.wrappedValue.insert(ref)
                }
            }
        }
    }
}

private struct FollowedArtwork: Hashable {
    let ref: ImageRef
    let width: Int
}

// MARK: - What is worked out from pictures

/// The backdrop blur, the colour at the top and the colours of a title logo,
/// each computed off the main thread and kept per picture. Views read what is
/// there and ask for the rest with `prepare`.
@MainActor
@Observable
final class ArtworkFacts {
    enum Kind { case ambient, topStrip, logo }

    private struct Facts {
        // Nil until computed; `.some(nil)` when the picture gave nothing.
        var ambient: AmbientArt??
        var topStrip: RGBColor??
        var logo: TitleLogoAnalysis??
    }

    private var facts: [ImageRef: Facts] = [:]
    @ObservationIgnored private var order: [ImageRef] = []
    private static let limit = 64

    func ambient(_ ref: ImageRef) -> AmbientArt? { facts[ref]?.ambient ?? nil }
    func topStrip(_ ref: ImageRef) -> RGBColor? { facts[ref]?.topStrip ?? nil }
    /// Nil while unknown, `.some(nil)` for a logo with nothing to measure.
    func logo(_ ref: ImageRef) -> TitleLogoAnalysis?? {
        guard let known = facts[ref] else { return nil }
        return known.logo
    }

    func clear() {
        facts.removeAll()
        order.removeAll()
    }

    func prepare(_ kind: Kind, of ref: ImageRef) async {
        guard !knows(kind, of: ref) else { return }
        guard let image = await source(ref, width: kind == .logo ? 320 : 160) else { return }
        switch kind {
        case .ambient:
            let value = await Task.detached(priority: .userInitiated) { AmbientArt.make(from: image) }.value
            keep(ref) { $0.ambient = .some(value) }
        case .topStrip:
            let value = await Task.detached(priority: .userInitiated) { RGBColor.topStrip(of: image) }.value
            keep(ref) { $0.topStrip = .some(value) }
        case .logo:
            let value = await Task.detached(priority: .userInitiated) { TitleLogoAnalysis.make(from: image) }.value
            keep(ref) { $0.logo = .some(value) }
        }
    }

    private func knows(_ kind: Kind, of ref: ImageRef) -> Bool {
        switch kind {
        case .ambient: facts[ref]?.ambient != nil
        case .topStrip: facts[ref]?.topStrip != nil
        case .logo: facts[ref]?.logo != nil
        }
    }

    private func keep(_ ref: ImageRef, _ update: (inout Facts) -> Void) {
        var value = facts[ref] ?? Facts()
        update(&value)
        facts[ref] = value
        order.removeAll { $0 == ref }
        order.append(ref)
        while order.count > Self.limit {
            facts.removeValue(forKey: order.removeFirst())
        }
    }

    private func source(_ ref: ImageRef, width: Int) async -> CGImage? {
        switch ref {
        case .asset(let name):
            #if os(iOS)
            return UIImage(named: name)?.cgImage
            #else
            return NSImage(named: name)?.cgImage(forProposedRect: nil, context: nil, hints: nil)
            #endif
        case .core(let id):
            // Goes on waiting through retries; ends without a picture only when
            // there is none or the view has gone.
            for await state in Artwork.pipeline.states(ArtworkRequest(imageId: id, pixels: Double(width))) {
                if case .ready(let image) = state { return image }
            }
            return nil
        }
    }
}
