import SwiftUI
import VeloxPlayer

struct PlayerPlaceholderView: View {
    let context: PlayerContext
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    private let palette = VeloxPalette.dark

    @ViewBuilder
    var body: some View {
        if let path = context.localFilePath {
            PlayerScreenView(onClose: { dismiss() })
                .task(id: path) {
                    let model = PlayerModel.shared
                    if model.currentURL?.path != path {
                        model.open(path: path, title: context.title)
                    }
                }
        } else {
            placeholderBody
        }
    }

    private var placeholderBody: some View {
        ZStack(alignment: .topLeading) {
            palette.background.ignoresSafeArea()
            VStack(spacing: 16) {
                Image(systemName: "play.circle.fill")
                    .font(.system(size: 64, weight: .regular))
                    .foregroundStyle(palette.lamp)
                Text(verbatim: context.title)
                    .veloxFont(.titleLarge)
                    .foregroundStyle(palette.text)
                    .multilineTextAlignment(.center)
                Text(verbatim: startText)
                    .veloxFont(.body)
                    .foregroundStyle(palette.secondaryText)
                if let qualityKey = context.qualityLabelKey {
                    Text(verbatim: qualityText(qualityKey))
                        .veloxFont(.caption)
                        .foregroundStyle(palette.dimText)
                }
                Text("player.placeholder")
                    .veloxFont(.tiny)
                    .foregroundStyle(palette.faintText)
                    .padding(.top, 8)
            }
            .padding(32)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            GlassBackButton(palette: palette) { dismiss() }
                .accessibilityIdentifier("placeholderBack")
                .padding(.leading, VeloxMetrics.phoneBackLeading)
                .padding(.top, VeloxMetrics.phoneBackTop)
        }
        .hiddenNavigationChrome()
    }

    private var startText: String {
        let template = L10n.template("format.playerStart", locale: locale)
        return String(format: template, locale: locale, VeloxFormat.clock(milliseconds: context.startMs))
    }

    private func qualityText(_ key: String) -> String {
        let template = L10n.template("format.playerQuality", locale: locale)
        return String(format: template, locale: locale, L10n.string(key, locale: locale))
    }
}
