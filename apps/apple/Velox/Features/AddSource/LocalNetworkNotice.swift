// What the "add source" sheet shows when the system keeps the app off the local
// network, and the way to the setting that changes it.
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

enum LocalNetworkSettings {
    /// Sent when the app is in front again.
    static var didReturn: Notification.Name {
        #if os(macOS)
        NSApplication.didBecomeActiveNotification
        #else
        UIApplication.didBecomeActiveNotification
        #endif
    }

    /// The app's page on iPhone and iPad; Privacy → Local Network on a Mac.
    static func open() {
        #if os(macOS)
        let page = "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork"
        if let url = URL(string: page) { NSWorkspace.shared.open(url) }
        #else
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        #endif
    }
}

struct LocalNetworkCard: View {
    @Environment(\.addSourceStrings) private var strings
    @SheetStyle private var style

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: strings("localNetwork.title"))
                .sourceFont(15, .semibold)
                .foregroundStyle(style.palette.text)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("addLocalNetwork")
            Text(verbatim: strings("localNetwork.text")).addSourceNote(style)
            Button(strings("localNetwork.open")) { LocalNetworkSettings.open() }
                .buttonStyle(AddSourceButtonStyle(kind: .quiet, fills: false))
                .padding(.top, 6)
                .accessibilityIdentifier("addOpenSettings")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .addSourceCard(style)
    }
}
