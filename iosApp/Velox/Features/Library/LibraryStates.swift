import SwiftUI

/// A screen's worth of one message and what to do about it.
struct LibraryMessageView: View {
    let symbol: String
    let title: String
    var message: String?
    var actionTitle: String?
    var identifier: String
    /// A smaller line under the button.
    var footnote: String?
    let palette: VeloxPalette
    var action: () -> Void = {}

    @ScaledMetric(relativeTo: .title3) private var titleSize: CGFloat = 20
    @ScaledMetric(relativeTo: .subheadline) private var bodySize: CGFloat = 14
    @ScaledMetric(relativeTo: .headline) private var buttonSize: CGFloat = 16

    var body: some View {
        VStack(spacing: 6) {
            Image(systemName: symbol)
                .font(.system(size: 34, weight: .regular))
                .foregroundStyle(palette.lampText)
                .padding(.bottom, 8)
                .accessibilityHidden(true)
            Text(verbatim: title)
                .font(.system(size: titleSize, weight: .semibold))
                .foregroundStyle(palette.text)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier(identifier)
            if let message {
                Text(verbatim: message)
                    .font(.system(size: bodySize))
                    .lineSpacing(bodySize * 0.42)
                    .foregroundStyle(palette.dimText)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: bodySize * 17.5)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let actionTitle {
                Button(action: action) {
                    Text(verbatim: actionTitle)
                        .font(.system(size: buttonSize, weight: .semibold))
                        .foregroundStyle(palette.isLight ? Color.white : VeloxPalette.lampInk)
                        .padding(.horizontal, 26)
                        .padding(.vertical, 8)
                        .frame(minHeight: 52)
                        .background(palette.lampFill, in: .veloxCapsule)
                        .contentShape(.veloxCapsule)
                }
                .buttonStyle(.plain)
                .padding(.top, 12)
                .accessibilityIdentifier("\(identifier)-action")
            }
            if let footnote {
                Text(verbatim: footnote)
                    .font(.system(size: bodySize * 0.86))
                    .foregroundStyle(palette.dimText)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: bodySize * 19)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 14)
                    .accessibilityIdentifier("\(identifier)-footnote")
            }
        }
        .padding(.horizontal, 30)
        .padding(.top, 44)
        .padding(.bottom, 40)
        .frame(maxWidth: .infinity)
    }
}

/// How far the first scan has got.
struct LibraryScanBanner: View {
    let progress: ScanProgress
    let text: LibraryText
    let palette: VeloxPalette

    @ScaledMetric(relativeTo: .subheadline) private var titleSize: CGFloat = 14
    @ScaledMetric(relativeTo: .footnote) private var detailSize: CGFloat = 13

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(verbatim: text.format("scan.title", progress.sourceName))
                .font(.system(size: titleSize, weight: .semibold))
                .foregroundStyle(palette.text)
            Text(verbatim: detail)
                .font(.system(size: detailSize).monospacedDigit())
                .lineSpacing(detailSize * 0.3)
                .padding(.top, 3)
                .foregroundStyle(palette.dimText)
                .fixedSize(horizontal: false, vertical: true)
            if let total = progress.totalFiles, total > 0 {
                GeometryReader { proxy in
                    ZStack(alignment: .leading) {
                        Capsule.veloxCapsule.fill(palette.hairline)
                        Capsule.veloxCapsule.fill(palette.lampFill)
                            .frame(width: proxy.size.width * min(1, CGFloat(progress.scannedFiles) / CGFloat(total)))
                    }
                }
                .frame(height: 4)
                .padding(.top, 10)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 13)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("libraryScan")
    }

    private var detail: String {
        if let total = progress.totalFiles {
            return text.format("scan.progress", progress.recognized, progress.scannedFiles, total)
        }
        return text.format("scan.progressUnknown", progress.recognized, progress.scannedFiles)
    }
}

/// Says which source is unreachable and offers to try it again.
struct LibraryOfflineBanner: View {
    let sources: [OfflineSource]
    let compact: Bool
    let text: LibraryText
    let palette: VeloxPalette
    let retry: () -> Void

    @ScaledMetric(relativeTo: .footnote) private var size: CGFloat = 13
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let name = sources.count == 1
            ? text.format("offline.one", sources[0].name)
            : text.format("offline.many", sources.count)
        let count = text.format("offline.count", sources.reduce(0) { $0 + $1.affectedCount })
        HStack(spacing: 9) {
            Image(systemName: "icloud")
                .font(.system(size: size + 4))
                .foregroundStyle(palette.secondaryText)
                .accessibilityHidden(true)
            (Text(verbatim: name).fontWeight(.semibold).foregroundStyle(palette.text)
                + Text(verbatim: count).foregroundStyle(palette.secondaryText))
                .font(.system(size: compact ? size : size + 1))
                .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("libraryOffline")
            Spacer(minLength: 4)
            Button(action: retry) {
                Text(verbatim: text("offline.retry"))
                    .font(.system(size: compact ? size : size + 1, weight: .semibold))
                    .foregroundStyle(palette.lampText)
                    .padding(.horizontal, 14)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.trailing, -14)
            .accessibilityIdentifier("libraryOfflineRetry")
        }
        .padding(.horizontal, 14)
        .frame(minHeight: compact ? 36 : 46)
        // The button is taller than the phone's thin banner.
        .padding(.vertical, compact ? -4 : 0)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: compact ? 18 : 16, style: .continuous))
        .padding(.top, compact ? 8 : 0)
        .padding(.bottom, compact ? -4 : 0)
    }
}

/// Grey places shown while the scan is still looking.
struct LibraryScanPlaceholders: View {
    let count: Int
    let filled: Int
    let layout: WallLayout
    let palette: VeloxPalette

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dimmed = false

    var body: some View {
        ZStack(alignment: .topLeading) {
            ForEach(0..<count, id: \.self) { index in
                let origin = layout.origin(of: filled + index)
                PosterPlaceholder(palette: palette, width: layout.width)
                    .offset(x: origin.x, y: origin.y)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .opacity(dimmed ? 0.55 : 1)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 1.3).repeatForever(autoreverses: true)) { dimmed = true }
        }
    }
}
