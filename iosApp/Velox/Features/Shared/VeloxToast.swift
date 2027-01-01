// The one toast every page uses.
import SwiftUI
#if os(iOS)
import UIKit
#endif

extension View {
    /// Shows the message at the bottom of this view, clear of the safe area.
    /// A new message replaces the one on screen.
    func veloxToast(_ toast: Binding<ToastMessage?>, palette: VeloxPalette) -> some View {
        modifier(VeloxToastModifier(toast: toast, palette: palette))
    }
}

extension EnvironmentValues {
    /// How much content lies before a view that shows toasts, such as the list
    /// beside a detail pane: the toast is centred over both.
    @Entry var veloxToastReach: CGFloat = 0
}

private struct VeloxToastModifier: ViewModifier {
    @Binding var toast: ToastMessage?
    let palette: VeloxPalette

    @Environment(\.veloxToastReach) private var reach
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif

    /// A phone's layout keeps it close to what is at the bottom.
    private var bottom: CGFloat {
        #if os(iOS)
        sizeClass == .compact || UIDevice.current.userInterfaceIdiom == .phone ? 12 : 24
        #else
        24
        #endif
    }

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                VeloxToastSlot(toast: $toast, palette: palette, edge: .bottom, inset: bottom)
                    .padding(.leading, -reach)
            }
            .veloxToastTimer($toast)
    }
}

/// Where a message comes and goes, `inset` away from one edge.
struct VeloxToastSlot: View {
    @Binding var toast: ToastMessage?
    let palette: VeloxPalette
    let edge: VerticalEdge
    let inset: CGFloat

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            if let toast {
                VeloxToastView(toast: toast, palette: palette) { self.toast = nil }
                    .padding(edge == .bottom ? .bottom : .top, inset)
                    .id(toast.id)
                    .transition(VeloxToastView.transition(from: edge, reduceMotion: reduceMotion))
            }
        }
        .animation(.easeOut(duration: 0.25), value: toast?.id)
    }
}

extension View {
    /// Reads the message out and takes it away when its time is up.
    func veloxToastTimer(_ toast: Binding<ToastMessage?>) -> some View {
        modifier(VeloxToastTimer(toast: toast))
    }
}

private struct VeloxToastTimer: ViewModifier {
    @Binding var toast: ToastMessage?
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    func body(content: Content) -> some View {
        content.task(id: toast?.id) {
            guard let shown = toast else { return }
            AccessibilityNotification.Announcement(shown.text).post()
            try? await Task.sleep(for: .seconds(shown.duration(voiceOver: voiceOver)))
            if !Task.isCancelled, toast?.id == shown.id { toast = nil }
        }
    }
}

/// The glass pill itself. Only its button takes taps; the rest lets them
/// through to what is underneath.
struct VeloxToastView: View {
    let toast: ToastMessage
    let palette: VeloxPalette
    /// Called before the undo runs.
    let dismiss: () -> Void

    @Environment(\.locale) private var locale
    @State private var height: CGFloat = 44

    private static let font = VeloxFontSpec(size: 15, weight: .medium, design: .default, relativeTo: .subheadline)
    private static let buttonFont = VeloxFontSpec(
        size: 15, weight: .semibold, design: .default, relativeTo: .subheadline)

    static func transition(from edge: VerticalEdge, reduceMotion: Bool) -> AnyTransition {
        reduceMotion ? .opacity : .offset(y: edge == .bottom ? 12 : -12).combined(with: .opacity)
    }

    var body: some View {
        HStack(spacing: 8) {
            Group {
                icon
                Text(verbatim: toast.text)
                    .veloxFont(Self.font)
                    .foregroundStyle(palette.text)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, toast.undo == nil ? 12 : 10)
            }
            .allowsHitTesting(false)
            if let undo = toast.undo {
                Button {
                    dismiss()
                    undo()
                } label: {
                    Text(verbatim: SourcesStrings(locale: locale)("undo"))
                        .veloxFont(Self.buttonFont)
                        .foregroundStyle(palette.lampText)
                        .fixedSize()
                        .padding(.horizontal, 14)
                        .frame(minHeight: 44)
                        .overlay(alignment: .leading) {
                            Rectangle().fill(palette.hairline).frame(width: 0.5)
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.leading, 4)
                .accessibilityIdentifier("toastUndo")
            }
        }
        .padding(.leading, 18)
        .padding(.trailing, toast.undo == nil ? 18 : 4)
        .frame(minHeight: 44)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        .background {
            // A single line is a capsule; more lines get a fixed corner.
            Color.clear
                .veloxGlass(cornerRadius: height > 48 ? 20 : height / 2)
                .shadow(color: .black.opacity(0.18), radius: 16, y: 8)
                .allowsHitTesting(false)
        }
        .frame(maxWidth: 420)
        .padding(.horizontal, 16)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("toast")
    }

    @ViewBuilder
    private var icon: some View {
        switch toast.kind {
        case .plain:
            EmptyView()
        case .success:
            symbol("checkmark", colour: palette.text)
        case .problem:
            symbol("exclamationmark.triangle", colour: palette.lampText)
        case .progress:
            ProgressView().controlSize(.small).accessibilityHidden(true)
        }
    }

    private func symbol(_ name: String, colour: Color) -> some View {
        Image(systemName: name)
            .veloxFont(Self.buttonFont)
            .foregroundStyle(colour)
            .accessibilityHidden(true)
    }
}
