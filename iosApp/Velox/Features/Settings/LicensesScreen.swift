// Open source licenses: the list of components, then one component's text.
import SwiftUI

extension LicenseList {
    static let bundled = LicenseList.load(from: Bundle.main.url(forResource: "Licenses", withExtension: "json"))
}

/// The header and rows of the list, inside a settings page.
struct LicenseListContent: View {
    let back: () -> Void
    let open: (LicenseList.Component) -> Void
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        SettingsHeader(title: strings("licenses"), backLabel: strings("back"), back: back)
            .padding(.bottom, 14)
        ForEach(["playback", "core"], id: \.self) { group in
            let components = LicenseList.bundled.group(group)
            Text(verbatim: strings("licenses." + group))
                .sourceFont(17, .semibold, style: .headline)
                .foregroundStyle(palette.text)
                .accessibilityAddTraits(.isHeader)
                .padding(.top, group == "playback" ? 0 : 26)
                .padding(.bottom, 10)
            // Hundreds of rows, so only those on screen are built.
            LazyVStack(spacing: 0) {
                ForEach(components) { component in
                    Button {
                        open(component)
                    } label: {
                        SettingsRow(title: component.name, detail: component.line) { SettingsArrow() }
                            .overlay(alignment: .top) {
                                if component.id != components.first?.id {
                                    Rectangle().fill(palette.hairline).frame(height: 0.5).padding(.leading, 16)
                                }
                            }
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("license-\(component.name)")
                }
            }
            .background(palette.surface)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
    }
}

struct LicenseTextContent: View {
    let component: LicenseList.Component
    let back: () -> Void
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        SettingsHeader(title: component.name, backLabel: strings("back"), back: back)
            .padding(.bottom, 14)
        SettingsGroup(top: 0) {
            if component.isPlaybackLGPL {
                Button {
                    openURL(AboutLinks.playbackRepository)
                } label: {
                    SettingsRow(title: strings("licenses.lgpl"), detail: AboutLinks.playbackRepository.absoluteString) {
                        SettingsArrow()
                    }
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("licenseLGPL")
            }
            if let url = URL(string: component.source) {
                Button {
                    openURL(url)
                } label: {
                    SettingsRow(title: strings("source"), detail: component.line) { SettingsArrow() }
                }
                .buttonStyle(.plain)
            }
        }
        LazyVStack(alignment: .leading, spacing: 12) {
            ForEach(Array(LicenseList.bundled.paragraphs(component).enumerated()), id: \.offset) { _, paragraph in
                Text(verbatim: paragraph)
                    .sourceFont(12, style: .caption)
                    .foregroundStyle(palette.dimText)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 18)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("licenseText")
    }
}
