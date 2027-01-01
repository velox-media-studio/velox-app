import SwiftUI

/// The one switch for automatic screenshots. Real glass makes a page drawn off
/// screen come out transparent, so flat fills stand in for it: launch with
/// `-flatGlass` or set `VELOX_FLAT_GLASS=1`. `-snapshot` implies it. A test in
/// the app's own process may set `flatGlass` itself.
enum ScreenshotMode {
    static var flatGlass: Bool = {
        #if DEBUG
        let process = ProcessInfo.processInfo
        return process.arguments.contains("-flatGlass") || process.arguments.contains("-snapshot")
            || process.environment["VELOX_FLAT_GLASS"] == "1"
        #else
        return false
        #endif
    }()
}

enum GlassLevel {
    case control
    case panel
}

private struct VeloxGlassModifier: ViewModifier {
    let cornerRadius: CGFloat
    let level: GlassLevel
    @Environment(\.colorScheme) private var colorScheme

    @ViewBuilder
    private func fallback<Content: View>(_ content: Content) -> some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        content
            .background {
                shape
                    .fill(.ultraThinMaterial)
                    .overlay(shape.fill(palette.glassTint))
                    .overlay(shape.strokeBorder(palette.glassHighlight, lineWidth: 0.5))
                    .shadow(color: .black.opacity(0.24), radius: 18, x: 0, y: 10)
            }
    }

    @ViewBuilder
    func body(content: Content) -> some View {
        if ScreenshotMode.flatGlass {
            let palette = VeloxPalette.palette(for: colorScheme)
            let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            content
                .background {
                    shape
                        .fill(level == .panel ? VeloxMetrics.fileInfoPanelTint.opacity(0.85) : palette.surface.opacity(0.85))
                        .overlay(shape.strokeBorder(palette.glassHighlight, lineWidth: 0.5))
                }
        } else {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            let glass: Glass = level == .panel
                ? .regular.tint(VeloxMetrics.fileInfoPanelTint.opacity(0.70))
                : .regular
            content.glassEffect(glass, in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
        } else {
            fallback(content)
        }
        #elseif os(macOS)
        if #available(macOS 26.0, *) {
            let glass: Glass = level == .panel
                ? .regular.tint(VeloxMetrics.fileInfoPanelTint.opacity(0.70))
                : .regular
            content.glassEffect(glass, in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
        } else {
            fallback(content)
        }
        #else
        fallback(content)
        #endif
        }
    }
}

/// Glass in a pill or a circle, with a thin rim that catches the light at two
/// corners.
private struct VeloxGlassPill: ViewModifier {
    @ViewBuilder
    func body(content: Content) -> some View {
        rimmed(backed(content))
    }

    @ViewBuilder
    private func backed(_ content: Content) -> some View {
        if ScreenshotMode.flatGlass {
            content.background(.white.opacity(0.12), in: .veloxCapsule)
        } else if #available(iOS 26.0, macOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: .veloxCapsule)
        } else {
            content.background(.ultraThinMaterial, in: .veloxCapsule)
        }
    }

    private func rimmed(_ content: some View) -> some View {
        content.overlay {
            Capsule.veloxCapsule
                .strokeBorder(LinearGradient(
                    stops: [
                        .init(color: .white.opacity(0.45), location: 0),
                        .init(color: .white.opacity(0.10), location: 0.3),
                        .init(color: .white.opacity(0.10), location: 0.68),
                        .init(color: .white.opacity(0.35), location: 1),
                    ],
                    startPoint: .topLeading, endPoint: .bottomTrailing
                ), lineWidth: 1)
                .allowsHitTesting(false)
        }
    }
}

extension View {
    func veloxGlassPill() -> some View {
        modifier(VeloxGlassPill())
    }

    func veloxGlass(cornerRadius: CGFloat, level: GlassLevel = .control) -> some View {
        modifier(VeloxGlassModifier(cornerRadius: cornerRadius, level: level))
    }
}

struct SystemTabChrome<Accessory: View>: ViewModifier {
    let accessory: Accessory
    let isAccessoryEnabled: Bool

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.1, *) {
            content
                .tabBarMinimizeBehavior(.onScrollDown)
                .tabViewBottomAccessory(isEnabled: isAccessoryEnabled) { accessory }
        } else if #available(iOS 26.0, *) {
            content
                .tabBarMinimizeBehavior(.onScrollDown)
                .tabViewBottomAccessory {
                    if isAccessoryEnabled {
                        accessory
                    }
                }
        } else {
            content
        }
        #else
        content
        #endif
    }
}

extension View {
    func veloxZoomSource(id: UInt64, namespace: Namespace.ID) -> some View {
        #if os(iOS)
        matchedTransitionSource(id: id, in: namespace)
        #else
        self
        #endif
    }

    func veloxZoomDestination(id: UInt64, namespace: Namespace.ID) -> some View {
        #if os(iOS)
        navigationTransition(.zoom(sourceID: id, in: namespace))
        #else
        self
        #endif
    }

    @ViewBuilder
    func veloxStatusBarHidden(_ hidden: Bool) -> some View {
        #if os(iOS)
        self.statusBarHidden(hidden)
        #else
        self
        #endif
    }

    @ViewBuilder
    func veloxDynamicType(_ size: DynamicTypeSize?) -> some View {
        if let size {
            dynamicTypeSize(size)
        } else {
            self
        }
    }
}
