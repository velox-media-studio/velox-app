#if os(macOS)
import AppKit
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import VeloxPlayer

/// Plays real files and reads back what goes to the screen. Skipped unless
/// `VELOX_HDR_MEDIA` names a folder holding `sdr.mkv`, `hdr10.mkv` and `hlg.mkv`.
extension SharedPlayerTests {
    @MainActor
    @Suite("HDR output", .serialized)
    struct PlayerHdrOutputTests {
        nonisolated private static let folder = ProcessInfo.processInfo.environment["VELOX_HDR_MEDIA"]

        @Test(.enabled(if: folder != nil), arguments: ["sdr", "hdr10", "hlg"])
        func theOutputFormatIsReadBack(name: String) async throws {
            let model = PlayerModel.shared
            let url = URL(fileURLWithPath: Self.folder!).appendingPathComponent("\(name).mkv")
            // Drawing needs a window; this one stays off the screen.
            let window = NSWindow(
                contentRect: NSRect(x: -4000, y: -4000, width: 640, height: 360), styleMask: .borderless,
                backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let view = NSView(frame: NSRect(x: 0, y: 0, width: 640, height: 360))
            view.wantsLayer = true
            view.layer?.addSublayer(model.layerHost.layer)
            model.layerHost.layer.frame = view.bounds
            window.contentView = view
            window.orderBack(nil)
            defer { window.close() }

            model.open(url: url, title: name)
            #expect(await PlayerSelfTest.waitUntil(timeout: 20) { model.status == .playing })
            let screen = window.screen ?? NSScreen.screens.first
            print("HDR-OUTPUT screen EDR", screen?.maximumPotentialExtendedDynamicRangeColorComponentValue ?? 0)
            for passthrough in [true, false, true] {
                model.engine?.perform { session in
                    var picture = session.state().picture
                    picture.hdrPassthrough = passthrough
                    try? session.setPicture(picture: picture)
                }
                try await Task.sleep(for: .seconds(2))
                var read: (output: Bool?, passthrough: Bool)?
                model.readDetails { read = ($0.details.video?.outputIsHdr, $0.hdrPassthrough) }
                #expect(await PlayerSelfTest.waitUntil(timeout: 5) { read != nil })
                print("HDR-OUTPUT", name, "source", model.video.hdr, "passthrough", read?.passthrough as Any,
                      "output_is_hdr", read?.output as Any)
                #expect(read?.passthrough == passthrough)
                if name == "sdr" { #expect(read?.output != true) }
            }
            model.close()
            _ = await PlayerSelfTest.waitUntil(timeout: 3) { model.status == .idle }
        }
    }
}
#endif
