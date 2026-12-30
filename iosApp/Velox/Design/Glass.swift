import SwiftUI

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
        if ProcessInfo.processInfo.arguments.contains("-snapshot") {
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

extension View {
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
