import Foundation
import Libmpv
import VeloxCoreBindings

/// Thin Apple helper kept for `Libmpv` dynamic symbol anchoring and debug
/// screenshot representation. All `libmpv` C calls, handle locking, and the
/// `mpv_wait_event` thread live in Rust (`crates/velox-player/src/mpv_c.rs`).
nonisolated enum MpvSwiftBridge {
    /// Forces the Apple linker to retain `Libmpv` symbols in the binary so
    /// Rust's `dlsym(RTLD_DEFAULT, ...)` resolves `mpv_*` reliably.
    static func ensureLinked() {
        _ = mpv_client_api_version()
    }

    #if DEBUG
    nonisolated struct RawScreenshot: Sendable {
        let width: Int
        let height: Int
        let stride: Int
        let data: [UInt8]

        init(_ ffi: FfiRawScreenshot) {
            self.width = Int(ffi.width)
            self.height = Int(ffi.height)
            self.stride = Int(ffi.stride)
            self.data = Array(ffi.data)
        }
    }
    #endif
}
