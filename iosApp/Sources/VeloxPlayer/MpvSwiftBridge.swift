import Foundation
import Libmpv
#if DEBUG
import os
#endif
import VeloxCoreBindings

/// Swift implementation of the Rust `FfiMpvBridge` callback interface.
///
/// All methods may be called from arbitrary threads. Locking rules:
/// - `handleLock` protects only the lifetime of the `mpv` handle. It tracks
///   active calls and a destroying flag; it is never held while an mpv call
///   runs, so a slow command does not block other calls. `destroyHandle` marks
///   the handle as destroying, waits for active calls to finish, then clears
///   the pointer before calling `mpv_terminate_destroy`.
/// - `eventLock` protects the event thread state and the weak `eventSession`.
/// - Lock order: never acquire `handleLock` while holding `eventLock`. Event
///   state is read or updated under `eventLock`, the lock is released, and only
///   then is the handle touched (for example by `mpv_wakeup`).
/// - `mpv_wait_event` runs on its own dedicated event thread and blocks until an
///   event or `mpv_wakeup` arrives; the event thread keeps the handle alive
///   because teardown always joins that thread before destroying the handle.
final class MpvSwiftBridge: NSObject, FfiMpvBridge, @unchecked Sendable {
    private let handleLock = NSCondition()
    private var mpv: OpaquePointer?
    private var activeCalls = 0
    private var destroying = false

    private let eventLock = NSCondition()
    private var eventThread: Thread?
    private var eventThreadRunning = false
    private var stopRequested = false
    private weak var eventSession: FfiPlayerSession?

    #if DEBUG
    private static let logger = Logger(
        subsystem: "io.github.veloxmediastudio.velox",
        category: "mpv"
    )
    #endif

    init(layerPointer: Int64) throws {
        super.init()
        guard let handle = mpv_create() else {
            throw Self.error(code: Int32(MPV_ERROR_NOMEM.rawValue))
        }
        var wid = layerPointer
        let rc = mpv_set_option(handle, "wid", MPV_FORMAT_INT64, &wid)
        if rc < 0 {
            mpv_destroy(handle)
            throw Self.error(code: rc)
        }
        handleLock.lock()
        mpv = handle
        handleLock.unlock()
    }

    deinit {
        // The owner calls shutdown() on a background thread. If the object is
        // released anyway, make sure no event thread or raw handle survives.
        stopEventLoop()
        destroyHandle()
    }

    // MARK: - FfiMpvBridge

    func setOption(name: String, value: String) throws {
        try withHandle { handle in
            let rc = name.withCString { namePtr in
                value.withCString { valuePtr in
                    mpv_set_option_string(handle, namePtr, valuePtr)
                }
            }
            if rc < 0 { throw Self.error(code: rc) }
        }
    }

    func setPropertyString(name: String, value: String) throws {
        try withHandle { handle in
            let rc = name.withCString { namePtr in
                value.withCString { valuePtr in
                    mpv_set_property_string(handle, namePtr, valuePtr)
                }
            }
            if rc < 0 { throw Self.error(code: rc) }
        }
    }

    func setPropertyBool(name: String, value: Bool) throws {
        try withHandle { handle in
            var flag: Int32 = value ? 1 : 0
            let rc = name.withCString { namePtr in
                mpv_set_property(handle, namePtr, MPV_FORMAT_FLAG, &flag)
            }
            if rc < 0 { throw Self.error(code: rc) }
        }
    }

    func setPropertyDouble(name: String, value: Double) throws {
        try withHandle { handle in
            var number = value
            let rc = name.withCString { namePtr in
                mpv_set_property(handle, namePtr, MPV_FORMAT_DOUBLE, &number)
            }
            if rc < 0 { throw Self.error(code: rc) }
        }
    }

    func command(args: [String]) throws {
        try withHandle { handle in
            try Self.withCStringArguments(args) { argv in
                let rc = mpv_command(handle, argv)
                if rc < 0 { throw Self.error(code: rc) }
            }
        }
    }

    func initialize() throws {
        try withHandle { handle in
            let rc = mpv_initialize(handle)
            if rc < 0 { throw Self.error(code: rc) }
            #if DEBUG
            _ = mpv_request_log_messages(handle, "warn")
            #endif
        }
    }

    func observeProperty(name: String, format: FfiPropertyFormat) throws {
        try withHandle { handle in
            let mpvFormat: mpv_format
            switch format {
            case .flag: mpvFormat = MPV_FORMAT_FLAG
            case .int64: mpvFormat = MPV_FORMAT_INT64
            case .double: mpvFormat = MPV_FORMAT_DOUBLE
            case .string: mpvFormat = MPV_FORMAT_STRING
            }
            let rc = name.withCString { namePtr in
                mpv_observe_property(handle, 0, namePtr, mpvFormat)
            }
            if rc < 0 { throw Self.error(code: rc) }
        }
    }

    func loadFile(args: [String]) throws -> Int64 {
        try withHandle { handle in
            try Self.withCStringArguments(args) { argv in
                var reply = mpv_node()
                let rc = mpv_command_ret(handle, argv, &reply)
                if rc < 0 { throw Self.error(code: rc) }
                defer { mpv_free_node_contents(&reply) }
                guard let entryId = Self.mapInt64(reply, key: "playlist_entry_id") else {
                    throw Self.error(code: Int32(MPV_ERROR_INVALID_PARAMETER.rawValue))
                }
                return entryId
            }
        }
    }

    func getPropertyString(name: String) throws -> String? {
        try withHandle { handle in
            var pointer: UnsafeMutablePointer<CChar>?
            let rc = name.withCString { namePtr in
                mpv_get_property(handle, namePtr, MPV_FORMAT_STRING, &pointer)
            }
            if rc < 0 {
                if rc == Int32(MPV_ERROR_PROPERTY_UNAVAILABLE.rawValue)
                    || rc == Int32(MPV_ERROR_PROPERTY_NOT_FOUND.rawValue) {
                    return nil
                }
                throw Self.error(code: rc)
            }
            guard let pointer else { return nil }
            defer { mpv_free(pointer) }
            return String(cString: pointer)
        }
    }


#if DEBUG
    struct RawScreenshot: Sendable {
        let width: Int
        let height: Int
        let stride: Int
        let data: [UInt8]
    }

    /// Debug/test helper: reads the last presented window frame through mpv's
    /// `screenshot-raw window`. Only used on macOS; the simulator's MoltenVK
    /// readback path aborts, so simulator tests use full-screen UI screenshots.
    func screenshotRawWindow() throws -> RawScreenshot {
        try withHandle { handle in
            let args = ["screenshot-raw", "window", "rgba"]
            let allocated: [UnsafeMutablePointer<CChar>?] = args.map { strdup($0) }
            defer { for pointer in allocated { free(pointer) } }
            var nodes = [mpv_node](repeating: mpv_node(), count: args.count)
            for index in 0..<args.count {
                nodes[index].format = MPV_FORMAT_STRING
                nodes[index].u.string = allocated[index]
            }
            let result: mpv_node = try nodes.withUnsafeMutableBufferPointer { buffer in
                var list = mpv_node_list()
                list.num = Int32(buffer.count)
                list.values = buffer.baseAddress
                list.keys = nil
                var command = mpv_node()
                command.format = MPV_FORMAT_NODE_ARRAY
                var reply = mpv_node()
                let rc = withUnsafeMutablePointer(to: &list) { listPointer -> Int32 in
                    command.u.list = listPointer
                    return withUnsafeMutablePointer(to: &command) { commandPointer in
                        mpv_command_node(handle, commandPointer, &reply)
                    }
                }
                if rc < 0 { throw Self.error(code: rc) }
                return reply
            }
            var reply = result
            defer { mpv_free_node_contents(&reply) }
            guard reply.format == MPV_FORMAT_NODE_MAP, let list = reply.u.list else {
                throw Self.error(code: Int32(MPV_ERROR_INVALID_PARAMETER.rawValue))
            }
            var width: Int64 = 0
            var height: Int64 = 0
            var stride: Int64 = 0
            var dataPointer: UnsafeMutableRawPointer?
            var dataSize = 0
            let count = Int(list.pointee.num)
            guard let keys = list.pointee.keys, let values = list.pointee.values else {
                throw Self.error(code: Int32(MPV_ERROR_INVALID_PARAMETER.rawValue))
            }
            for index in 0..<count {
                guard let keyPtr = keys[index] else { continue }
                let key = String(cString: keyPtr)
                let value = values[index]
                switch key {
                case "w": if value.format == MPV_FORMAT_INT64 { width = value.u.int64 }
                case "h": if value.format == MPV_FORMAT_INT64 { height = value.u.int64 }
                case "stride": if value.format == MPV_FORMAT_INT64 { stride = value.u.int64 }
                case "data":
                    if value.format == MPV_FORMAT_BYTE_ARRAY, let bytes = value.u.ba {
                        dataPointer = bytes.pointee.data
                        dataSize = bytes.pointee.size
                    }
                default: break
                }
            }
            guard width > 0, height > 0, let dataPointer else {
                throw Self.error(code: Int32(MPV_ERROR_INVALID_PARAMETER.rawValue))
            }
            let buffer = UnsafeRawBufferPointer(start: dataPointer, count: dataSize)
            return RawScreenshot(width: Int(width), height: Int(height), stride: Int(stride), data: Array(buffer))
        }
    }
    #endif

    // MARK: - Event thread

    /// Starts forwarding mpv events and property changes to `session`.
    ///
    /// Must be called after the Rust session object has been constructed (it
    /// initializes mpv and registers property observations) and before the
    /// first file is opened. Events emitted before this thread starts remain
    /// queued in mpv and are delivered once `mpv_wait_event` begins reading.
    /// The loop waits indefinitely for events and is interrupted by
    /// `mpv_wakeup` from `stopEventLoop`.
    func startEventLoop(session: FfiPlayerSession) {
        eventLock.lock()
        if eventThreadRunning {
            eventSession = session
            eventLock.unlock()
            return
        }
        eventSession = session
        stopRequested = false
        eventThreadRunning = true
        let thread = Thread { [weak self] in
            self?.runEventLoop()
        }
        thread.name = "velox-mpv-events"
        thread.qualityOfService = .userInitiated
        eventThread = thread
        eventLock.unlock()
        thread.start()
    }

    /// Stops and joins the mpv event thread. Never call from the main thread or
    /// from the event thread itself; the player control queue calls it.
    func stopEventLoop() {
        eventLock.lock()
        let running = eventThreadRunning
        stopRequested = true
        let thread = eventThread
        eventLock.unlock()
        // Wake the blocking mpv_wait_event(-1) call. mpv guarantees that a
        // wakeup is not lost if the event thread has not entered the wait yet.
        if running {
            try? withHandle { handle in
                mpv_wakeup(handle)
            }
        }
        if running, thread !== Thread.current {
            eventLock.lock()
            while eventThreadRunning {
                eventLock.wait()
            }
            eventLock.unlock()
        }
        eventLock.lock()
        eventThread = nil
        eventSession = nil
        eventLock.unlock()
    }

    private func isStopRequested() -> Bool {
        eventLock.lock()
        defer { eventLock.unlock() }
        return stopRequested
    }

    private func runEventLoop() {
        defer {
            eventLock.lock()
            eventThreadRunning = false
            eventThread = nil
            eventLock.broadcast()
            eventLock.unlock()
        }
        guard let handle = currentHandle() else { return }
        while true {
            if isStopRequested() { break }
            guard let event = mpv_wait_event(handle, -1) else { continue }
            if isStopRequested() { break }
            let eventId = event.pointee.event_id
            if eventId == MPV_EVENT_NONE { continue }
            handleEvent(event)
        }
    }

    private func handleEvent(_ event: UnsafeMutablePointer<mpv_event>) {
        let eventId = event.pointee.event_id
        switch eventId {
        case MPV_EVENT_PROPERTY_CHANGE:
            guard let data = event.pointee.data else { return }
            let property = data.assumingMemoryBound(to: mpv_event_property.self).pointee
            guard let nameCString = property.name else { return }
            let name = String(cString: nameCString)
            let value = Self.propertyValue(from: property)
            deliverToSession { try $0.onPropertyChanged(name: name, value: value) }

        case MPV_EVENT_START_FILE:
            var entryId: Int64 = 0
            if let data = event.pointee.data {
                entryId = data.assumingMemoryBound(to: mpv_event_start_file.self).pointee.playlist_entry_id
            }
            deliverToSession { try $0.onEvent(event: .startFile(entryId: entryId)) }

        case MPV_EVENT_FILE_LOADED:
            deliverToSession { try $0.onEvent(event: .fileLoaded) }

        case MPV_EVENT_SEEK:
            deliverToSession { try $0.onEvent(event: .seek) }

        case MPV_EVENT_PLAYBACK_RESTART:
            deliverToSession { try $0.onEvent(event: .playbackRestart) }

        case MPV_EVENT_END_FILE:
            var entryId: Int64 = 0
            var reason: FfiEndFileReason = .unknown
            var errorCode: Int64 = 0
            if let data = event.pointee.data {
                let endFile = data.assumingMemoryBound(to: mpv_event_end_file.self).pointee
                entryId = endFile.playlist_entry_id
                errorCode = Int64(endFile.error)
                switch endFile.reason {
                case MPV_END_FILE_REASON_EOF: reason = .eof
                case MPV_END_FILE_REASON_STOP: reason = .stop
                case MPV_END_FILE_REASON_QUIT: reason = .quit
                case MPV_END_FILE_REASON_ERROR: reason = .error
                case MPV_END_FILE_REASON_REDIRECT: reason = .redirect
                default: reason = .unknown
                }
            }
            deliverToSession {
                try $0.onEvent(event: .endFile(entryId: entryId, reason: reason, errorCode: errorCode))
            }

        case MPV_EVENT_SHUTDOWN:
            deliverToSession { try $0.onEvent(event: .shutdown) }

        case MPV_EVENT_LOG_MESSAGE:
            #if DEBUG
            if let data = event.pointee.data {
                let msg = data.assumingMemoryBound(to: mpv_event_log_message.self).pointee
                let prefix = msg.prefix.map { String(cString: $0) } ?? ""
                let text = msg.text.map { String(cString: $0) } ?? ""
                // Filenames and URLs may appear in mpv log lines; keep the
                // entire message private so it is not persisted in clear text.
                Self.logger.debug("mpv \(prefix, privacy: .private) \(text, privacy: .private)")
            }
            #endif

        default:
            break
        }
    }

    private func deliverToSession(_ body: (FfiPlayerSession) throws -> Void) {
        eventLock.lock()
        let session = eventSession
        eventLock.unlock()
        guard let session else { return }
        do {
            try body(session)
        } catch {
            #if DEBUG
            Self.logger.debug("mpv event callback failed: \(String(describing: error), privacy: .private)")
            #endif
        }
    }

    private static func propertyValue(from property: mpv_event_property) -> FfiPropertyValue {
        switch property.format {
        case MPV_FORMAT_NONE:
            return .unavailable
        case MPV_FORMAT_FLAG:
            guard let data = property.data else { return .unavailable }
            let value = data.assumingMemoryBound(to: Int32.self).pointee
            return .flag(value != 0)
        case MPV_FORMAT_INT64:
            guard let data = property.data else { return .unavailable }
            let value = data.assumingMemoryBound(to: Int64.self).pointee
            return .int64(value)
        case MPV_FORMAT_DOUBLE:
            guard let data = property.data else { return .unavailable }
            let value = data.assumingMemoryBound(to: Double.self).pointee
            return .double(value)
        case MPV_FORMAT_STRING:
            guard let data = property.data else { return .unavailable }
            let stringPointer = data.assumingMemoryBound(to: UnsafeMutablePointer<CChar>?.self).pointee
            guard let stringPointer else { return .unavailable }
            return .text(String(cString: stringPointer))
        default:
            return .unavailable
        }
    }

    // MARK: - Teardown

    /// Destroys the mpv handle. Must run on a background thread after the
    /// event thread has stopped. Never call on the main thread.
    func terminateMpv() {
        stopEventLoop()
        destroyHandle()
    }

    private func destroyHandle() {
        handleLock.lock()
        if destroying {
            handleLock.unlock()
            return
        }
        destroying = true
        while activeCalls > 0 {
            handleLock.wait()
        }
        let handle = mpv
        mpv = nil
        handleLock.broadcast()
        handleLock.unlock()
        if let handle {
            mpv_terminate_destroy(handle)
        }
    }

    // MARK: - Helpers

    private func currentHandle() -> OpaquePointer? {
        handleLock.lock()
        defer { handleLock.unlock() }
        return mpv
    }

    func withHandle<T>(_ body: (OpaquePointer) throws -> T) throws -> T {
        handleLock.lock()
        while destroying && mpv != nil {
            handleLock.wait()
        }
        guard let handle = mpv, !destroying else {
            handleLock.unlock()
            throw Self.error(code: Int32(MPV_ERROR_UNINITIALIZED.rawValue))
        }
        activeCalls += 1
        handleLock.unlock()
        defer {
            handleLock.lock()
            activeCalls -= 1
            if activeCalls == 0 {
                handleLock.broadcast()
            }
            handleLock.unlock()
        }
        return try body(handle)
    }

    private static func withCStringArguments<T>(
        _ args: [String],
        _ body: (UnsafeMutablePointer<UnsafePointer<CChar>?>) throws -> T
    ) throws -> T {
        var allocated: [UnsafeMutablePointer<CChar>?] = []
        allocated.reserveCapacity(args.count + 1)
        for arg in args {
            guard let ptr = strdup(arg) else {
                for p in allocated { free(p) }
                throw error(code: Int32(MPV_ERROR_NOMEM.rawValue))
            }
            allocated.append(ptr)
        }
        defer {
            for p in allocated where p != nil {
                free(p)
            }
        }
        var pointers: [UnsafePointer<CChar>?] = allocated.map { $0.map { UnsafePointer($0) } }
        pointers.append(nil)
        return try pointers.withUnsafeMutableBufferPointer { buffer in
            return try body(buffer.baseAddress!)
        }
    }

    private static func mapInt64(_ node: mpv_node, key: String) -> Int64? {
        guard node.format == MPV_FORMAT_NODE_MAP, let list = node.u.list else { return nil }
        let count = Int(list.pointee.num)
        guard let keys = list.pointee.keys, let values = list.pointee.values else { return nil }
        for index in 0..<count {
            guard let keyPtr = keys[index] else { continue }
            if String(cString: keyPtr) == key {
                let value = values[index]
                if value.format == MPV_FORMAT_INT64 {
                    return value.u.int64
                }
                if value.format == MPV_FORMAT_DOUBLE {
                    return Int64(value.u.double_)
                }
            }
        }
        return nil
    }

    private static func error(code: Int32) -> VeloxFfiError {
        let message: String
        if let pointer = mpv_error_string(code) {
            message = String(cString: pointer)
        } else {
            message = "mpv error \(code)"
        }
        return .Playback(kind: .other, code: Int64(code), detail: message)
    }
}
