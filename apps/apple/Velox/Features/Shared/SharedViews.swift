import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private struct VeloxAppearanceKey: EnvironmentKey {
    static let defaultValue: ColorScheme? = nil
}

extension EnvironmentValues {
    var veloxAppearance: ColorScheme? {
        get { self[VeloxAppearanceKey.self] }
        set { self[VeloxAppearanceKey.self] = newValue }
    }
}

struct ArtworkView<Missing: View>: View {
    let ref: ImageRef?
    let palette: VeloxPalette
    /// The pixels to ask for, when the page already knows them.
    var pixels: Double?
    var aspect: Double = 16 / 9
    /// Shown when there is no picture to be had.
    @ViewBuilder let missing: () -> Missing
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        Color.clear
            .overlay { picture }
            .clipped()
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var picture: some View {
        switch ref {
        case .asset(let name):
            Image(name)
                .resizable()
                .scaledToFill()
        case .core(let id):
            GeometryReader { proxy in
                CoreArtwork(request: ArtworkRequest(imageId: id, pixels: pixels ?? ArtworkRequest.pixels(
                    frameWidth: proxy.size.width, frameHeight: proxy.size.height, aspect: aspect, scale: displayScale
                ))) { phase in
                    switch phase {
                    case .image(let image):
                        Image(decorative: image, scale: displayScale)
                            .resizable()
                            .scaledToFill()
                            .frame(width: proxy.size.width, height: proxy.size.height)
                    case .loading:
                        Rectangle().fill(VeloxDesign.artworkFallbackGradient(for: palette))
                    case .failed:
                        missing()
                    }
                }
            }
        case nil:
            missing()
        }
    }
}

extension ArtworkView where Missing == ArtworkFallback {
    init(ref: ImageRef?, palette: VeloxPalette, pixels: Double? = nil, aspect: Double = 16 / 9) {
        self.init(ref: ref, palette: palette, pixels: pixels, aspect: aspect) {
            ArtworkFallback(palette: palette)
        }
    }
}

struct ArtworkFallback: View {
    let palette: VeloxPalette

    var body: some View {
        Rectangle().fill(VeloxDesign.artworkFallbackGradient(for: palette))
    }
}

struct AmbientBackdrop: View {
    let ref: ImageRef?
    /// How much of the usual colour comes through.
    var strength: Double = 1
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var visible: ImageRef?

    var body: some View {
        GeometryReader { proxy in
            if let ref, let art = Artwork.facts.ambient(ref) {
                Image(decorative: art.image, scale: 1)
                    .resizable()
                    .scaledToFill()
                    .frame(width: proxy.size.width + VeloxMetrics.ambientOverscan * 2,
                           height: proxy.size.height + VeloxMetrics.ambientOverscan * 2)
                    .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
                    .saturation(1.7)
                    .opacity(((appearanceOverride ?? systemColorScheme) == .dark ? art.tone.darkOpacity : art.tone.lightOpacity) * strength * (visible == ref ? 1 : 0))
                    .clipped()
            }
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
        .task(id: ref) {
            visible = nil
            guard let ref else { return }
            let known = Artwork.facts.ambient(ref) != nil
            await Artwork.facts.prepare(.ambient, of: ref)
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: known ? 0.25 : 0.35)) { visible = ref }
        }
    }
}

struct OfflineNote: View {
    let text: String
    let palette: VeloxPalette

    var body: some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: "icloud")
                .font(.system(size: 17, weight: .regular))
                .foregroundStyle(palette.secondaryText)
                .accessibilityHidden(true)
            Text(verbatim: text)
                .veloxFont(.meta)
                .foregroundStyle(palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("offlineNote")
    }
}

struct FlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        var maxX: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > maxWidth + 1 {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            x += size.width + spacing
            maxX = max(maxX, x - spacing)
            rowHeight = max(rowHeight, size.height)
        }
        return CGSize(width: maxX, height: y + rowHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxWidth = bounds.width
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > maxWidth + 1 {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            subview.place(at: CGPoint(x: bounds.minX + x, y: bounds.minY + y), proposal: ProposedViewSize(size))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
    }
}

struct MetaLine: View {
    let parts: [String]
    let palette: VeloxPalette
    var accessibilityIdentifier: String = "metaLine"

    var body: some View {
        FlowLayout(spacing: 4) {
            ForEach(Array(parts.enumerated()), id: \.offset) { index, part in
                Text(verbatim: index == parts.count - 1 ? part : "\(part) ·")
                    .veloxFont(.meta)
                    .foregroundStyle(palette.secondaryText)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: parts.joined(separator: " · ")))
        .accessibilityIdentifier(accessibilityIdentifier)
    }
}

enum TitleStyle {
    case phoneHero
    case padHero
    case poster

    var font: VeloxFontSpec {
        switch self {
        case .phoneHero: .displayPhone
        case .padHero: .displayPad
        case .poster: .posterTitle
        }
    }

    var logoMaxHeight: CGFloat {
        switch self {
        case .phoneHero: 88
        case .padHero: 100
        case .poster: 44
        }
    }

    var logoMaxWidth: CGFloat {
        switch self {
        case .phoneHero: 282
        case .padHero: 432
        case .poster: 100
        }
    }
}

struct TitleLockup: View {
    let title: String
    let originalTitle: String?
    let titleLogoImage: ImageRef?
    let palette: VeloxPalette
    let style: TitleStyle
    let shadow: Bool
    var accessibilityIdentifier: String = "detailTitle"
    var availableWidth: CGFloat? = nil
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .largeTitle) private var typeScale: CGFloat = 1
    @ScaledMetric(relativeTo: .body) private var bodyReference: CGFloat = 15
    @Environment(\.displayScale) private var displayScale

    private var displayTitle: String {
        if locale.identifier.lowercased().hasPrefix("en"), let originalTitle, !originalTitle.isEmpty {
            return originalTitle
        }
        return title
    }

    private var clampedScale: CGFloat {
        min(1.2, max(1, typeScale))
    }

    private var logoMaxWidth: CGFloat {
        if let availableWidth, availableWidth > 0 {
            return availableWidth * 0.8
        }
        return style.logoMaxWidth
    }

    @ViewBuilder
    private var logoContent: some View {
        switch titleLogoImage {
        case .asset(let name):
            logo(Image(name), analysis: Artwork.facts.logo(.asset(name)))
        case .core(let id):
            if Artwork.present(titleLogoImage) == nil {
                textTitle
            } else {
                CoreArtwork(request: ArtworkRequest(imageId: id, pixels: logoMaxWidth * displayScale)) { phase in
                    coreLogo(phase, analysis: Artwork.facts.logo(.core(id)))
                }
            }
        case nil:
            textTitle
        }
    }

    /// One box for every state, so that nothing moves when the logo arrives.
    @ViewBuilder
    private func coreLogo(_ phase: ArtworkPhase, analysis: TitleLogoAnalysis??) -> some View {
        switch phase {
        case .image(let image) where analysis != nil:
            logo(Image(decorative: image, scale: displayScale), analysis: analysis)
                .frame(minHeight: style.logoMaxHeight, alignment: .bottomLeading)
        case .failed:
            textTitle.frame(minHeight: style.logoMaxHeight, alignment: .bottomLeading)
        default:
            Color.clear.frame(width: logoMaxWidth, height: style.logoMaxHeight)
        }
    }

    /// The logo, or the title in text when a coloured logo would not be legible.
    /// Until that is known the logo holds its place without being seen.
    @ViewBuilder
    private func logo(_ image: Image, analysis: TitleLogoAnalysis??) -> some View {
        let measured = analysis ?? nil
        let lowContrast = measured.map { $0.contrastAgainstBackground(isLight: palette.isLight) < 3.0 } ?? false
        if lowContrast && measured?.isMonochrome == false {
            textTitle
        } else {
            let tint = lowContrast && measured?.isMonochrome == true ? palette.text : nil
            logoImage(image, tint: tint)
                .opacity(analysis == nil ? 0 : 1)
        }
    }

    @ViewBuilder
    private func logoImage(_ image: Image, tint: Color?) -> some View {
        if let tint {
            image
                .resizable()
                .renderingMode(.template)
                .scaledToFit()
                .foregroundStyle(tint)
                .frame(maxWidth: logoMaxWidth, maxHeight: style.logoMaxHeight, alignment: .leading)
                .accessibilityLabel(Text(verbatim: displayTitle))
                .accessibilityIdentifier(accessibilityIdentifier)
        } else {
            image
                .resizable()
                .scaledToFit()
                .frame(maxWidth: logoMaxWidth, maxHeight: style.logoMaxHeight, alignment: .leading)
                .accessibilityLabel(Text(verbatim: displayTitle))
                .accessibilityIdentifier(accessibilityIdentifier)
        }
    }

    private var textTitle: some View {
        let size: CGFloat = {
            switch style {
            case .poster: return 15
            case .phoneHero: return VeloxSpec.heroTitleSize(for: displayTitle, compact: true, bodySize: bodyReference, scale: typeScale)
            case .padHero: return VeloxSpec.heroTitleSize(for: displayTitle, compact: false, bodySize: bodyReference, scale: typeScale)
            }
        }()
        return Text(verbatim: displayTitle)
            .font(.system(size: size, weight: .bold, design: style == .poster ? .serif : .default))
            .foregroundStyle(palette.text)
            .lineLimit(style == .poster ? 3 : VeloxMetrics.titleMaxLines)
            .multilineTextAlignment(.leading)
            .lineSpacing(size * 0.02)
            .shadow(color: shadow ? .black.opacity(0.45) : .clear, radius: 15, x: 0, y: 2)
            .accessibilityIdentifier(accessibilityIdentifier)
    }

    var body: some View {
        logoContent
            .task(id: titleLogoImage) {
                if let titleLogoImage { await Artwork.facts.prepare(.logo, of: titleLogoImage) }
            }
    }
}

struct GlassIconButton: View {
    let systemName: String
    let accessibilityKey: String
    let palette: VeloxPalette
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(palette.text)
                .frame(width: VeloxMetrics.iconButton, height: VeloxMetrics.iconButton)
        }
        .buttonStyle(.plain)
        .veloxGlass(cornerRadius: VeloxMetrics.iconButton / 2)
        .accessibilityLabel(Text(LocalizedStringKey(accessibilityKey)))
    }
}

struct GlassBackButton: View {
    let palette: VeloxPalette
    let action: () -> Void

    var body: some View {
        GlassIconButton(systemName: "chevron.left", accessibilityKey: "a11y.back", palette: palette, action: action)
    }
}

struct LoadingStateView: View {
    let palette: VeloxPalette

    var body: some View {
        VStack(spacing: 14) {
            ProgressView()
                .tint(palette.lamp)
                .controlSize(.large)
            Text("common.loading")
                .veloxFont(.body)
                .foregroundStyle(palette.dimText)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct FailureStateView: View {
    let palette: VeloxPalette
    let retry: () -> Void

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 30, weight: .regular))
                .foregroundStyle(palette.dimText)
            Text("common.error.title")
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
            Text("common.error.message")
                .veloxFont(.caption)
                .foregroundStyle(palette.dimText)
                .multilineTextAlignment(.center)
            Button(action: retry) {
                Text("common.retry")
                    .veloxFont(.button)
                    .foregroundStyle(VeloxPalette.lampInk)
                    .padding(.horizontal, 26)
                    .padding(.vertical, 12)
                    .background(palette.lamp, in: Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 8)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// A title that left the library while its page was open.
struct RemovedStateView: View {
    let palette: VeloxPalette
    let back: () -> Void

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: "film")
                .font(.system(size: 30, weight: .regular))
                .foregroundStyle(palette.dimText)
            Text("detail.removed")
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("removedTitle")
            Button(action: back) {
                Text("a11y.back")
                    .veloxFont(.button)
                    .foregroundStyle(VeloxPalette.lampInk)
                    .padding(.horizontal, 26)
                    .padding(.vertical, 12)
                    .background(palette.lamp, in: Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 8)
            .accessibilityIdentifier("removedBack")
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct LampPlayButtonModifier: ViewModifier {
    let palette: VeloxPalette
    let compact: Bool
    let isEnabled: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if compact && isEnabled {
            content
                .background {
                    Capsule()
                        .fill(LinearGradient(colors: [Color(hex: 0xFFE6BF), Color(hex: 0xFFCB80)], startPoint: .top, endPoint: .bottom))
                        .overlay {
                            Capsule()
                                .strokeBorder(
                                    LinearGradient(colors: [.white.opacity(0.95), .white.opacity(0.12)], startPoint: .top, endPoint: .bottom),
                                    lineWidth: 1
                                )
                        }
                        .shadow(color: Color(red: 1, green: 196 / 255, blue: 110 / 255).opacity(0.30), radius: 17, x: 0, y: 10)
                }
        } else if isEnabled {
            content.background(palette.lamp, in: Capsule())
        } else {
            content.background(palette.raisedSurface, in: Capsule())
        }
    }
}

struct DetailActionLabel: View {
    let systemName: String
    let titleKey: String
    let palette: VeloxPalette
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        Group {
            if dynamicTypeSize.isAccessibilitySize {
                HStack(spacing: 10) {
                    icon
                    label
                    if fillWidth { Spacer(minLength: 0) }
                }
                .padding(.vertical, 8)
                .frame(minWidth: minWidth, maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
            } else if fillWidth {
                VStack(spacing: 5) {
                    icon
                    label
                }
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity)
            } else {
                VStack(spacing: 5) {
                    icon
                    label
                }
                .padding(.vertical, 6)
                .frame(minWidth: minWidth, alignment: .leading)
            }
        }
    }

    private var icon: some View {
        Image(systemName: systemName)
            .font(.system(size: 21, weight: .regular))
            .foregroundStyle(palette.text)
            .frame(width: 26, height: 26)
            .accessibilityHidden(true)
    }

    private var label: some View {
        Text(LocalizedStringKey(titleKey))
            .veloxFont(.tiny)
            .foregroundStyle(palette.text)
            .lineLimit(1)
            .multilineTextAlignment(.center)
    }
}

struct DetailActionButton: View {
    let systemName: String
    let titleKey: String
    let palette: VeloxPalette
    var accessibilityIdentifier: String? = nil
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            DetailActionLabel(systemName: systemName, titleKey: titleKey, palette: palette, fillWidth: fillWidth, minWidth: minWidth)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityIdentifier ?? "")
    }
}

struct LibraryMoreMenu: View {
    let hasFileInfo: Bool
    let palette: VeloxPalette
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    /// An item shows only when there is an action behind it.
    var onRematch: (() -> Void)? = nil
    let onFileInfo: () -> Void
    var onShowInSource: (() -> Void)? = nil

    var body: some View {
        Menu {
            if let onRematch {
                Button(action: onRematch) {
                    Label(LocalizedStringKey("detail.more.rematch"), systemImage: "arrow.triangle.2.circlepath")
                }
            }
            if hasFileInfo {
                Button(action: onFileInfo) {
                    Label(LocalizedStringKey("detail.more.fileInfo"), systemImage: "info.circle")
                }
            }
            if let onShowInSource {
                Button(action: onShowInSource) {
                    Label(LocalizedStringKey("detail.more.showInSource"), systemImage: "folder")
                }
            }
        } label: {
            DetailActionLabel(systemName: "ellipsis", titleKey: "detail.more", palette: palette, fillWidth: fillWidth, minWidth: minWidth)
        }
        .accessibilityIdentifier("moreButton")
        #if os(macOS)
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        #endif
    }
}

struct FileInfoSheet: View {
    let fileName: String
    let folder: String
    let sourceName: String
    let metadata: FileMetadata
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride

    private var colorScheme: ColorScheme { appearanceOverride ?? systemColorScheme }
    private var palette: VeloxPalette { .palette(for: colorScheme) }

    private var rows: [(key: String, value: String)] {
        var result: [(String, String)] = []
        if !fileName.isEmpty { result.append(("fileInfo.fileName", fileName)) }
        if !folder.isEmpty { result.append(("fileInfo.folder", folder)) }
        if !sourceName.isEmpty { result.append(("fileInfo.source", sourceName)) }
        if metadata.sizeBytes > 0 {
            result.append(("fileInfo.size", VeloxFormat.fileSize(bytes: metadata.sizeBytes, locale: locale)))
        }
        if let duration = metadata.durationMs, duration > 0 {
            result.append(("fileInfo.duration", VeloxFormat.durationText(milliseconds: duration, locale: locale)))
        }
        if let width = metadata.width, let height = metadata.height, width > 0, height > 0 {
            result.append(("fileInfo.resolution", "\(width) × \(height)"))
        }
        if let codec = VeloxSpec.videoCodecLabel(metadata.videoCodec) {
            result.append(("fileInfo.videoCodec", codec))
        }
        if let range = dynamicRange {
            result.append(("fileInfo.dynamicRange", range))
        }
        if let codec = VeloxSpec.audioCodecLabel(metadata.audioCodec, locale: locale) {
            result.append(("fileInfo.audioCodec", codec))
        }
        if let channels = VeloxSpec.channelLabel(metadata.audioChannels, locale: locale) {
            result.append(("fileInfo.channels", channels))
        }
        return result
    }

    private var dynamicRange: String? {
        if metadata.hdrFormat == .sdr { return "SDR" }
        return VeloxSpec.hdrLabel(metadata.hdrFormat, locale: locale)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        HStack(alignment: .firstTextBaseline, spacing: 16) {
                            Text(LocalizedStringKey(row.key))
                                .veloxFont(.caption)
                                .foregroundStyle(palette.dimText)
                                .frame(width: 88, alignment: .leading)
                            Text(verbatim: row.value)
                                .veloxFont(.body)
                                .foregroundStyle(palette.text)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(.vertical, 11)
                        if index < rows.count - 1 {
                            Rectangle().fill(palette.hairline).frame(height: 0.5)
                        }
                    }
                }
                .padding(.horizontal, 24)
                .padding(.top, 8)
            }
            .background(palette.background)
            .navigationTitle(Text("fileInfo.title"))
            .inlineNavigationTitle()
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: { Text("common.close").foregroundStyle(palette.lampText) }
                }
            }
        }
        .preferredColorScheme(colorScheme)
        .tint(palette.lampText)
        #if os(iOS)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #endif
        .accessibilityIdentifier("fileInfoSheet")
    }
}

/// The panel for a file with everything known about it; lists carry only its
/// size and colour.
struct LibraryFileInfoSheet: View {
    let client: any LibraryClient
    let fileId: UInt64
    let fileName: String
    let folder: String
    let sourceName: String
    let metadata: FileMetadata
    @State private var full: FileMetadata?

    var body: some View {
        FileInfoSheet(fileName: fileName, folder: folder, sourceName: sourceName, metadata: full ?? metadata)
            .task(id: fileId) { full = try? await client.fileMetadata(fileId: fileId) }
    }
}

private struct SynopsisMetrics: Equatable {
    var width: CGFloat = 0
    var fullHeight: CGFloat = 0
    var limitedHeight: CGFloat = 0
}

private struct SynopsisMetricsKey: PreferenceKey {
    static var defaultValue = SynopsisMetrics()
    static func reduce(value: inout SynopsisMetrics, nextValue: () -> SynopsisMetrics) {
        let next = nextValue()
        guard next.width > 0 else { return }
        if abs(value.width - next.width) > 0.5 {
            value = next
        } else {
            if next.fullHeight > 0 { value.fullHeight = next.fullHeight }
            if next.limitedHeight > 0 { value.limitedHeight = next.limitedHeight }
        }
    }
}

struct CollapsibleSynopsis: View {
    let text: String
    let palette: VeloxPalette
    var accessibilityIdentifier: String = "synopsisText"
    @State private var expanded = false
    @State private var metrics = SynopsisMetrics()

    private var canExpand: Bool {
        metrics.width > 0 && metrics.fullHeight > 0 && metrics.limitedHeight > 0 &&
            metrics.fullHeight > metrics.limitedHeight + 0.5
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: text)
                .veloxFont(.synopsis)
                .foregroundStyle(palette.secondaryText)
                .lineSpacing(7)
                .lineLimit(expanded ? nil : 5)
                .fixedSize(horizontal: false, vertical: true)
                .background {
                    GeometryReader { proxy in
                        ZStack(alignment: .topLeading) {
                            Text(verbatim: text)
                                .veloxFont(.synopsis)
                                .lineSpacing(7.5)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(width: proxy.size.width, alignment: .topLeading)
                                .background {
                                    GeometryReader { inner in
                                        Color.clear.preference(
                                            key: SynopsisMetricsKey.self,
                                            value: SynopsisMetrics(width: proxy.size.width, fullHeight: inner.size.height, limitedHeight: 0)
                                        )
                                    }
                                }
                            Text(verbatim: text)
                                .veloxFont(.synopsis)
                                .lineSpacing(7.5)
                                .lineLimit(5)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(width: proxy.size.width, alignment: .topLeading)
                                .background {
                                    GeometryReader { inner in
                                        Color.clear.preference(
                                            key: SynopsisMetricsKey.self,
                                            value: SynopsisMetrics(width: proxy.size.width, fullHeight: 0, limitedHeight: inner.size.height)
                                        )
                                    }
                                }
                        }
                        .hidden()
                    }
                }
                .onPreferenceChange(SynopsisMetricsKey.self) { value in
                    metrics = value
                }
                .accessibilityIdentifier(accessibilityIdentifier)
            if canExpand {
                Button {
                    withAnimation(VeloxMotion.quick) { expanded.toggle() }
                } label: {
                    Text(expanded ? LocalizedStringKey("common.less") : LocalizedStringKey("comment.more"))
                        .veloxFont(.captionStrong)
                        .foregroundStyle(palette.lampText)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("synopsisToggle")
            }
        }
    }
}

struct TopScrollMask: View {
    let palette: VeloxPalette
    var topInset: CGFloat? = nil
    /// Over `PlainPageBackground`, whose colour changes across the page.
    var plain = false

    var body: some View {
        if plain {
            PlainPageBackground.gradient(palette)
                .mask(alignment: .top) {
                    VStack(spacing: 0) {
                        Color.black.frame(height: (topInset ?? 0) + 44)
                        LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom)
                            .frame(height: 24)
                        Spacer(minLength: 0)
                    }
                }
                .ignoresSafeArea()
                .allowsHitTesting(false)
        } else {
            solidMask
        }
    }

    private var solidMask: some View {
        GeometryReader { proxy in
            let inset = max(topInset ?? proxy.safeAreaInsets.top, 0)
            let total = inset + 68
            let solid = max(0, total - 24)
            VStack(spacing: 0) {
                palette.background
                    .frame(height: solid)
                LinearGradient(
                    colors: [palette.background, palette.background.opacity(0)],
                    startPoint: .top,
                    endPoint: .bottom
                )
                .frame(height: 24)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .ignoresSafeArea(edges: .top)
        .allowsHitTesting(false)
    }
}

/// The background of a page with no picture: one gradient over the whole
/// screen, under the status bar and the home indicator too.
struct PlainPageBackground: View {
    let palette: VeloxPalette

    static func gradient(_ palette: VeloxPalette) -> LinearGradient {
        VeloxDesign.artworkFallbackGradient(for: palette)
    }

    var body: some View {
        Self.gradient(palette).ignoresSafeArea()
    }
}

/// A column that starts under the navigation bar has nothing scrolled there:
/// without this the system draws a band of its own across the top of it.
/// With `hidden` false the system's default stays.
struct TopScrollEdgeHidden: ViewModifier {
    let hidden: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectHidden(hidden, for: .top)
        } else {
            content
        }
        #else
        content
        #endif
    }
}

struct ScrollEdgeEffectModifier: ViewModifier {
    let active: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            if active {
                content.scrollEdgeEffectStyle(.soft, for: .top)
            } else {
                content.scrollEdgeEffectHidden(true, for: .top)
            }
        } else {
            content
        }
        #else
        content
        #endif
    }
}

#if os(iOS)
/// The system's swipe back, for pages that hide the navigation bar or its back
/// button, which turns it off.
struct SystemSwipeBack: UIViewControllerRepresentable {
    /// Also take swipes that start anywhere on the page, where the system can.
    var wholePage = false
    /// How many pages are on the stack, and how to leave the top one: for the
    /// swipes the system loses.
    var depth: (() -> Int)?
    var goBack: (() -> Void)?

    func makeUIViewController(context: Context) -> Helper {
        let helper = Helper()
        helper.wholePage = wholePage
        helper.depth = depth
        helper.goBack = goBack
        return helper
    }

    func updateUIViewController(_ uiViewController: Helper, context: Context) {
        uiViewController.attach()
    }

    final class Helper: UIViewController {
        var wholePage = false
        var depth: (() -> Int)?
        var goBack: (() -> Void)?

        override func loadView() {
            let view = UIView()
            view.isUserInteractionEnabled = false
            self.view = view
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            attach()
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            attach()
        }

        func attach() {
            guard let navigationController else { return }
            let rule = SwipeBackRule.attach(to: navigationController, wholePage: wholePage)
            if let depth { rule.depth = depth }
            if let goBack { rule.goBack = goBack }
        }
    }
}

/// When a swipe may go back. Lives as long as its navigation controller.
private final class SwipeBackRule: NSObject, UIGestureRecognizerDelegate {
    private static var key: UInt8 = 0
    /// Swipes starting this close to the right edge belong to the scroll rail.
    private static let railWidth: CGFloat = 64
    /// How far a finger travels before its direction means something.
    private static let slop: CGFloat = 3
    private var touchStart = CGPoint.zero
    private var overScrolledRow = false
    private weak var navigationController: UINavigationController?

    var depth: (() -> Int)?
    var goBack: (() -> Void)?
    private var depthAtStart: Int?

    static func attach(to navigationController: UINavigationController, wholePage: Bool) -> SwipeBackRule {
        let rule = objc_getAssociatedObject(navigationController, &key) as? SwipeBackRule ?? {
            let rule = SwipeBackRule()
            rule.navigationController = navigationController
            objc_setAssociatedObject(navigationController, &key, rule, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return rule
        }()
        var gestures = [navigationController.interactivePopGestureRecognizer]
        if #available(iOS 26.0, *), wholePage {
            gestures.append(navigationController.interactiveContentPopGestureRecognizer)
        }
        for case let gesture? in gestures {
            gesture.delegate = rule
            gesture.isEnabled = true
            gesture.removeTarget(rule, action: #selector(follow(_:)))
            gesture.addTarget(rule, action: #selector(follow(_:)))
        }
        return rule
    }

    /// Now and then a swipe that went far enough ends and the page stays. Such a
    /// swipe goes back once the transition is over.
    @objc private func follow(_ gesture: UIGestureRecognizer) {
        guard let pan = gesture as? UIPanGestureRecognizer, let view = pan.view else { return }
        if gesture.state == .began { depthAtStart = depth?() }
        guard gesture.state == .ended, let before = depthAtStart else { return }
        depthAtStart = nil
        let speed = pan.velocity(in: view).x
        let moved = pan.location(in: view).x - touchStart.x
        // Past halfway, or thrown past it, and not on the way back.
        guard speed >= 0, moved + speed * 0.2 > view.bounds.width / 2 else { return }
        let check = { [weak self] in
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(400))
                guard let self, self.navigationController?.transitionCoordinator == nil else { return }
                if self.depth?() == before { self.goBack?() }
            }
        }
        if let coordinator = navigationController?.transitionCoordinator {
            coordinator.animate(alongsideTransition: nil) { _ in _ = check() }
        } else {
            _ = check()
        }
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        touchStart = touch.location(in: gestureRecognizer.view)
        overScrolledRow = Self.isOverScrolledRow(touch.view)
        return true
    }

    /// Whether the touch is on something that can still scroll back sideways.
    private static func isOverScrolledRow(_ view: UIView?) -> Bool {
        var next = view
        while let view = next {
            if let scroll = view as? UIScrollView, scroll.contentSize.width > scroll.bounds.width + 1,
               scroll.contentOffset.x > -scroll.adjustedContentInset.left + 1 {
                return true
            }
            next = view.superview
        }
        return false
    }

    func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let navigationController, navigationController.viewControllers.count > 1,
              navigationController.transitionCoordinator == nil
        else {
            return false
        }
        guard gesture !== navigationController.interactivePopGestureRecognizer,
              let pan = gesture as? UIPanGestureRecognizer, let view = pan.view
        else { return true }
        // Anywhere else on the page: only a mostly level swipe to the right.
        // The direction is where the finger has gone since it touched; speed
        // only decides while it has hardly moved.
        let place = pan.location(in: view)
        let moved = CGPoint(x: place.x - touchStart.x, y: place.y - touchStart.y)
        let velocity = pan.velocity(in: view)
        let direction = hypot(moved.x, moved.y) >= Self.slop ? moved : velocity
        return direction.x > 0 && direction.x > abs(direction.y) * 1.5
            && !overScrolledRow && touchStart.x < view.bounds.width - Self.railWidth
    }

    /// The list's own scrolling waits until this swipe has said no.
    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
    ) -> Bool {
        other is UIPanGestureRecognizer && other.view is UIScrollView
    }
}

struct SidebarHider: UIViewControllerRepresentable {
    let hidden: Bool

    func makeUIViewController(context: Context) -> Helper {
        let controller = Helper()
        controller.hidden = hidden
        return controller
    }

    func updateUIViewController(_ uiViewController: Helper, context: Context) {
        uiViewController.hidden = hidden
        uiViewController.apply()
    }

    static func dismantleUIViewController(_ uiViewController: Helper, coordinator: ()) {
        uiViewController.restore()
    }

    final class Helper: UIViewController {
        var hidden = false
        private weak var targetTabBarController: UITabBarController?
        private var originalHidden: Bool?
        private var originalMode: UITabBarController.Mode?

        override func loadView() {
            let view = UIView()
            view.isUserInteractionEnabled = false
            self.view = view
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            apply()
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            apply()
        }

        override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            apply()
        }

        func apply() {
            guard let controller = findTabBarController() else { return }
            targetTabBarController = controller
            if #available(iOS 18.0, *) {
                if originalHidden == nil {
                    originalHidden = controller.sidebar.isHidden
                }
                if originalMode == nil {
                    originalMode = controller.mode
                }
                if controller.sidebar.isHidden != hidden {
                    controller.sidebar.isHidden = hidden
                }
                let desiredMode: UITabBarController.Mode = hidden ? .tabBar : (originalMode ?? controller.mode)
                if controller.mode != desiredMode {
                    controller.mode = desiredMode
                }
            }
        }

        func restore() {
            guard let controller = targetTabBarController else { return }
            if #available(iOS 18.0, *) {
                if let originalHidden {
                    controller.sidebar.isHidden = originalHidden
                }
                if let originalMode {
                    controller.mode = originalMode
                }
            }
        }

        private func findTabBarController() -> UITabBarController? {
            var root: UIViewController? = view.window?.rootViewController
            if root == nil {
                root = UIApplication.shared.connectedScenes
                    .compactMap { $0 as? UIWindowScene }
                    .flatMap(\.windows)
                    .first(where: \.isKeyWindow)?.rootViewController
            }
            if let root, let found = Self.search(root) { return found }
            var parent = self.parent
            while let current = parent {
                if let tab = current as? UITabBarController { return tab }
                if let found = Self.search(current) { return found }
                parent = current.parent
            }
            return nil
        }

        private static func search(_ controller: UIViewController) -> UITabBarController? {
            if let tab = controller as? UITabBarController { return tab }
            for child in controller.children {
                if let found = search(child) { return found }
            }
            if let presented = controller.presentedViewController, let found = search(presented) {
                return found
            }
            return nil
        }
    }
}
#endif

/// The round back button of pages that draw their own.
struct VeloxBackButton: View {
    let color: Color
    let darkScrim: Bool
    let isCompact: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                if darkScrim {
                    Circle().fill(Color(hex: 0x0A0A0C).opacity(0.42))
                }
                Image(systemName: "chevron.left")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(color)
            }
            .frame(width: 44, height: 44)
            .contentShape(Circle())
            #if os(iOS)
            .offset(x: veloxBackButtonLeadingOffset(isCompact: isCompact))
            #endif
        }
        .frame(width: 44, height: 44)
        .contentShape(Circle())
        .buttonStyle(.plain)
        .accessibilityLabel(Text("a11y.back"))
        .accessibilityIdentifier("backButton")
    }
}

/// Puts the back button at the leading end of the toolbar.
struct VeloxBackToolbarItem: ToolbarContent {
    let button: VeloxBackButton

    var body: some ToolbarContent {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            ToolbarItem(placement: .veloxLeading) { button }
                .sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .veloxLeading) { button }
        }
        #else
        ToolbarItem(placement: .veloxLeading) { button }
        #endif
    }
}

extension ToolbarItemPlacement {
    static var veloxLeading: ToolbarItemPlacement {
        #if os(iOS)
        return .topBarLeading
        #else
        return .automatic
        #endif
    }
}

enum TopStripAnalyzer {
    /// The fallback until the picture has been read, and when there is none.
    static func phoneStatusScheme(
        ref: ImageRef?,
        scrimAlpha: Double,
        gradientHeight: CGFloat,
        stripHeight: CGFloat,
        fallback: ColorScheme
    ) -> ColorScheme {
        guard let ref, let rgb = Artwork.facts.topStrip(ref) else { return fallback }
        let alpha = TopStripRules.averageScrimAlpha(
            maxAlpha: scrimAlpha, gradientHeight: gradientHeight, stripHeight: stripHeight)
        return TopStripRules.prefersWhiteText(over: rgb, scrimAlpha: alpha) ? .dark : .light
    }
}

struct TopStatusScrim: View {
    let ref: ImageRef
    var height: CGFloat = 110
    var maxOpacity: Double = 0.6

    var body: some View {
        let alpha = Artwork.facts.topStrip(ref)
            .map { TopStripRules.whiteScrimOpacity(over: $0, maxOpacity: maxOpacity) } ?? 0
        LinearGradient(
            colors: [Color.black.opacity(alpha), Color.black.opacity(0)],
            startPoint: .top,
            endPoint: .bottom
        )
        .frame(height: height)
        .frame(maxWidth: .infinity)
        .allowsHitTesting(false)
        .task(id: ref) { await Artwork.facts.prepare(.topStrip, of: ref) }
    }
}

#if os(iOS)
func veloxBackButtonLeadingOffset(isCompact: Bool) -> CGFloat {
    if isCompact { return 0 }
    if #available(iOS 26.0, *) { return 18 }
    return 8
}
#endif

enum VeloxWindow {
    static var safeAreaTop: CGFloat {
        #if os(iOS)
        return UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)?.safeAreaInsets.top ?? 0
        #else
        return 0
        #endif
    }
}

extension View {
    @ViewBuilder
    func hiddenNavigationBar() -> some View {
        #if os(iOS)
        self.toolbar(.hidden, for: .navigationBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func hiddenNavigationChrome() -> some View {
        #if os(iOS)
        self
            .toolbar(.hidden, for: .navigationBar)
            .toolbar(.hidden, for: .tabBar)
        #else
            self
        #endif
    }

    @ViewBuilder
    func inlineNavigationTitle() -> some View {
        #if os(iOS)
        self.navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }

    @ViewBuilder
    func hiddenTabBar() -> some View {
        #if os(iOS)
        self.toolbar(.hidden, for: .tabBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func transparentSystemNavigationBar(colorScheme: ColorScheme?) -> some View {
        #if os(iOS)
        self
            .toolbar(.visible, for: .navigationBar)
            .toolbarBackground(.hidden, for: .navigationBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func sidebarHidden(_ hidden: Bool) -> some View {
        #if os(iOS)
        background {
            SidebarHider(hidden: hidden)
                .frame(width: 0, height: 0)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
        #else
        self
        #endif
    }
}
