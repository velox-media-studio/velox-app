import Foundation
// import Libmpv
// import VeloxCore

/// Shell for the Swift implementation of Rust UniFFI `FfiMpvBridge`.
/// The native side creates the mpv handle, sets `wid` to the `CAMetalLayer`,
/// and forwards mpv property changes and events to `FfiPlayerController`.
final class MpvSwiftBridge /*: FfiMpvBridge */ {
    private var mpvHandle: OpaquePointer?

    init() {
        // mpvHandle = mpv_create()
    }

    func setOption(name: String, value: String) throws {
        // mpv_set_option_string(ctx, name, value)
        _ = (name, value)
    }

    func setPropertyString(name: String, value: String) throws {
        // mpv_set_property_string(ctx, name, value)
        _ = (name, value)
    }

    func setPropertyBool(name: String, value: Bool) throws {
        // var flag: Int32 = value ? 1 : 0
        // mpv_set_property(ctx, name, MPV_FORMAT_FLAG, &flag)
        _ = (name, value)
    }

    func setPropertyDouble(name: String, value: Double) throws {
        // var v = value
        // mpv_set_property(ctx, name, MPV_FORMAT_DOUBLE, &v)
        _ = (name, value)
    }

    func command(args: [String]) throws {
        // Invoke mpv_command(ctx, args)
        _ = args
    }

    func initialize() throws {
        // mpv_initialize(ctx)
    }

    func observeProperty(name: String, format: FfiPropertyFormat) throws {
        // mpv_observe_property(ctx, 0, name, format.mpvFormat)
        _ = (name, format)
    }

    func loadFile(args: [String]) throws -> Int64 {
        // mpv_command_ret(ctx, args, &result) and return
        // result["playlist_entry_id"]
        throw NSError(domain: "VeloxMpvBridgeShell", code: -1)
    }

    func getPropertyString(name: String) throws -> String? {
        // mpv_get_property_string(ctx, name), free with mpv_free
        _ = name
        return nil
    }
}
