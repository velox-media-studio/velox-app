// The first page: servers found on the network, the ways to add one by hand,
// and opening a single file.
import SwiftUI

struct AddSourceChooseView: View {
    let model: SourceSetupModel
    /// `nil` when folders of this device cannot be added.
    let chooseLocalFolder: (() -> Void)?
    let openFile: () -> Void
    /// The sources that are already there.
    var sources: [SourceItem] = []

    @Environment(\.addSourceStrings) private var strings
    @SheetStyle private var style

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.nearbyDenied {
                LocalNetworkCard().padding(.bottom, 26)
            } else if !model.nearby.isEmpty {
                AddSourceSectionTitle(text: strings("nearby"))
                nearby.padding(.bottom, 26)
            } else if model.searching {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(verbatim: strings("searching")).addSourceNote(style)
                }
                .padding(.bottom, 22)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("addSearching")
            }
            AddSourceSectionTitle(text: strings("manual"))
            manual
            Button(strings("openFile")) {
                model.stopAwaitingNearby()
                openFile()
            }
                .buttonStyle(AddSourceButtonStyle(kind: .plain))
                .padding(.top, 14)
                .accessibilityIdentifier("addOpenFile")
        }
    }

    private var nearby: some View {
        VStack(spacing: 0) {
            ForEach(Array(model.nearby.enumerated()), id: \.element.id) { index, server in
                if index > 0 {
                    Rectangle().fill(style.palette.hairline).frame(height: 0.5).padding(.leading, 51)
                }
                Button {
                    model.choose(server)
                } label: {
                    row(
                        icon: server.kind.isMediaServer ? "tv" : server.kind == .webdav ? "cloud" : "externaldrive",
                        tint: style.palette.dimText, title: server.name, text: detail(server), chevron: true,
                        titleLines: 1
                    )
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("addNearby-\(server.name)")
            }
        }
        .addSourceCard(style)
    }

    private func detail(_ server: NearbyServer) -> String {
        let kind = !server.note.isEmpty ? server.note
            : server.kind == .smb ? strings("nearby.smb") : SourceSetupStrings.kindName(server.kind)
        let separator = strings.locale.identifier.hasPrefix("zh") ? "，" : ", "
        let looking = model.awaitedNearby?.id == server.id
        var parts = [kind, server.address.isEmpty
            ? strings(looking ? "nearby.looking" : "nearby.noAddress") : server.address]
        if NearbyRules.isAdded(server, sources: sources) { parts.append(strings("nearby.added")) }
        return parts.joined(separator: separator)
    }

    private var manual: some View {
        // Side by side where there is room, else one above the other.
        let layout = style.compact || chooseLocalFolder != nil
            ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 10))
        return layout {
            if let chooseLocalFolder {
                tile(
                    icon: "folder", title: strings("local", DeviceName.name(strings.locale)),
                    text: strings("local.text", DeviceName.inSentence(strings.locale)),
                    identifier: "addLocal") {
                        model.stopAwaitingNearby()
                        chooseLocalFolder()
                    }
            }
            tile(
                icon: "externaldrive", title: strings("share"), text: strings("share.text"),
                identifier: "addShare"
            ) {
                model.chooseNetworkShare()
            }
            tile(icon: "tv", title: strings("server"), text: strings("server.text"), identifier: "addServer") {
                model.chooseMediaServer()
            }
        }
    }

    private func tile(
        icon: String, title: String, text: String, identifier: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            row(icon: icon, tint: style.palette.lampText, title: title, text: text, chevron: false)
                .frame(minHeight: 70)
                .addSourceCard(style)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(identifier)
    }

    private func row(
        icon: String, tint: Color, title: String, text: String, chevron: Bool, titleLines: Int? = nil
    ) -> some View {
        HStack(spacing: 13) {
            Image(systemName: icon)
                .font(.system(size: 21))
                .foregroundStyle(tint)
                .frame(width: 24)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: title).sourceFont(15, .semibold).foregroundStyle(style.palette.text)
                    .lineLimit(titleLines)
                Text(verbatim: text).addSourceNote(style)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if chevron {
                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(style.palette.faintText)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 11)
        .frame(minHeight: 62)
        .contentShape(Rectangle())
    }
}
