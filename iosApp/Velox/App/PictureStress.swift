#if DEBUG && os(iOS)
import QuartzCore
import SwiftUI
import UIKit

/// Stands behind a picture that has nothing to show yet, so that the measurement
/// can count the empty places that are on screen.
struct BlankMark: UIViewRepresentable {
    static let marks = NSHashTable<UIView>.weakObjects()

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        Self.marks.add(view)
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {}

    static var onScreen: Int {
        marks.allObjects.count { view in
            guard let window = view.window else { return false }
            return view.convert(view.bounds, to: window).intersects(window.bounds)
        }
    }
}

/// Measures the picture pipeline on a long wall: `-uiCase pictures` gives 600
/// posters from a slow stand-in source and `-uiCase pictures-none` the same
/// wall with none, to tell the cost of the pictures from that of the wall.
/// The wall is scrolled to the end and back and the result is written to the
/// file named by `VELOX_STRESS_OUT`.
@MainActor
final class PictureStress: NSObject {
    nonisolated static let count = 600
    private static let speed = 3000.0
    private static var running: PictureStress?

    static var isRunning: Bool { running != nil }
    /// Pictures the wall asked the source for.
    static var asked = 0

    /// Frames of one stretch of the scroll, and those with an empty place in them.
    private struct Blanks {
        var frames = 0
        var withBlank = 0
        var most = 0

        mutating func count(_ blanks: Int) {
            frames += 1
            if blanks > 0 { withBlank += 1 }
            most = max(most, blanks)
        }

        var text: String { "\(withBlank) of \(frames) frames, at most \(most) at once" }
    }

    static func start(caseName: String) {
        guard caseName.hasPrefix("pictures") else { return }
        let files = Task.detached(priority: .userInitiated) { StressSource.writeFiles(count: count) }
        if caseName == "pictures" { Artwork.pipeline.source = StressSource(files: files) }
        let stress = PictureStress()
        running = stress
        Task {
            _ = await files.value
            try? await Task.sleep(for: .seconds(4))
            stress.begin()
        }
    }

    private enum Phase: String { case down, up }

    private weak var scroll: UIScrollView?
    private var link: CADisplayLink?
    private var phase = Phase.down
    private var previous: CFTimeInterval = 0
    private var frames: [Phase: [Double]] = [.down: [], .up: []]
    private var startFootprint = 0
    private var peakFootprint = 0
    private var stillFor = 0.0
    private var travelled = 0.0
    private var blankDown = Blanks()
    private var blankNearBack = Blanks()
    private var blankBack = Blanks()
    private var startResident = 0
    private var askedDown = 0
    private var peakResident = 0
    private let watchdog = StallWatchdog()

    private func begin() {
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        scroll = windows.flatMap(Self.scrollViews)
            .max { $0.contentSize.height < $1.contentSize.height }
        guard scroll != nil else { return report("no scroll view") }
        startFootprint = Self.footprint()
        peakFootprint = startFootprint
        startResident = Self.resident()
        peakResident = startResident
        watchdog.start()
        Self.asked = 0
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    private static func scrollViews(in view: UIView) -> [UIScrollView] {
        let own = (view as? UIScrollView).map { [$0] } ?? []
        return own + view.subviews.flatMap(scrollViews)
    }

    @objc private func tick(_ link: CADisplayLink) {
        defer { previous = link.timestamp }
        guard previous > 0, let scroll else { return }
        let elapsed = link.timestamp - previous
        frames[phase]?.append(elapsed * 1000)
        peakFootprint = max(peakFootprint, Self.footprint())
        peakResident = max(peakResident, Self.resident())
        let blanks = BlankMark.onScreen
        if phase == .down {
            blankDown.count(blanks)
        } else {
            blankBack.count(blanks)
            if travelled <= scroll.bounds.height * 3 { blankNearBack.count(blanks) }
        }

        // A long frame must not turn into a jump past content.
        let step = Self.speed * min(elapsed, 1.0 / 30)
        let top = -scroll.adjustedContentInset.top
        let bottom = scroll.contentSize.height - scroll.bounds.height
        let y = scroll.contentOffset.y
        if phase == .down {
            scroll.contentOffset.y = min(bottom, y + step)
            // The wall loads by pages, so the end can move.
            stillFor = y >= bottom - 1 ? stillFor + elapsed : 0
            if stillFor > 1.5 {
                askedDown = Self.asked
                phase = .up
            }
        } else {
            scroll.contentOffset.y = max(top, y - step)
            travelled += step
            if y <= top + 1 { finish() }
        }
    }

    private func finish() {
        link?.invalidate()
        let longest = watchdog.stop()
        var lines: [String] = []
        for phase in [Phase.down, .up] {
            let sorted = (frames[phase] ?? []).sorted()
            guard !sorted.isEmpty else { continue }
            lines.append(String(
                format: "%@: frames %d, median %.1f ms, p99 %.1f ms, max %.1f ms, over 50 ms %d",
                phase.rawValue, sorted.count, sorted[sorted.count / 2], sorted[sorted.count * 99 / 100],
                sorted[sorted.count - 1], sorted.filter { $0 > 50 }.count
            ))
        }
        lines.append(String(format: "longest main thread wait %.1f ms, waits over 50 ms %d",
                            longest.longest, longest.over))
        lines.append(String(format: "memory: start %.0f MB, peak %.0f MB, growth %.0f MB",
                            Double(startFootprint) / 1_048_576, Double(peakFootprint) / 1_048_576,
                            Double(peakFootprint - startFootprint) / 1_048_576))
        lines.append("decoded pictures held: \(Artwork.pipeline.memoryUsed / 1_048_576) MB")
        lines.append(String(format: "resident: start %.0f MB, peak %.0f MB, growth %.0f MB",
                            Double(startResident) / 1_048_576, Double(peakResident) / 1_048_576,
                            Double(peakResident - startResident) / 1_048_576))
        lines.append("pictures asked for: \(askedDown) on the way down, \(Self.asked - askedDown) on the way back")
        lines.append("empty places on screen, down: \(blankDown.text)")
        lines.append("empty places on screen, first three screens back: \(blankNearBack.text)")
        lines.append("empty places on screen, whole way back: \(blankBack.text)")
        report(lines.joined(separator: "\n"))
    }

    private func report(_ text: String) {
        guard let path = ProcessInfo.processInfo.environment["VELOX_STRESS_OUT"] else { return print(text) }
        try? (text + "\n").write(toFile: path, atomically: true, encoding: .utf8)
    }

    private static func footprint() -> Int {
        var info = task_vm_info_data_t()
        var size = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(size)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &size)
            }
        }
        return result == KERN_SUCCESS ? Int(info.phys_footprint) : 0
    }

    private static func resident() -> Int {
        var info = mach_task_basic_info_data_t()
        var size = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(size)) {
                task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &size)
            }
        }
        return result == KERN_SUCCESS ? Int(info.resident_size) : 0
    }
}

/// How long work sent to the main thread waits before it runs.
private nonisolated final class StallWatchdog: @unchecked Sendable {
    private let queue = DispatchQueue(label: "velox.stall", qos: .userInteractive)
    private let lock = NSLock()
    private var longest = 0.0
    private var over = 0
    private var running = true

    func start() {
        queue.async { [self] in
            while lock.withLock({ running }) {
                let sent = DispatchTime.now().uptimeNanoseconds
                DispatchQueue.main.sync {}
                let waited = Double(DispatchTime.now().uptimeNanoseconds - sent) / 1_000_000
                lock.withLock {
                    longest = max(longest, waited)
                    if waited > 50 { over += 1 }
                }
                usleep(4000)
            }
        }
    }

    func stop() -> (longest: Double, over: Int) {
        lock.withLock {
            running = false
            return (longest, over)
        }
    }
}

/// Answers for any picture after 30 to 80 milliseconds with a 1000x1500 JPEG.
private struct StressSource: ArtworkSource {
    let files: Task<[String], Never>

    func request(imageId: UInt64, minWidthPx: UInt32) -> any ArtworkFetch {
        MainActor.assumeIsolated { PictureStress.asked += 1 }
        return StressFetch(files: files, index: Int(imageId % UInt64(PictureStress.count)))
    }

    nonisolated static func writeFiles(count: Int) -> [String] {
        let folder = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("stress")
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let size = CGSize(width: 1000, height: 1500)
        return (0..<count).map { index in
            let url = folder.appendingPathComponent("\(index).jpg")
            if FileManager.default.fileExists(atPath: url.path) { return url.path }
            autoreleasepool {
                let data = UIGraphicsImageRenderer(size: size, format: format).jpegData(withCompressionQuality: 0.85) { context in
                    let hue = CGFloat(index % 97) / 97
                    UIColor(hue: hue, saturation: 0.5, brightness: 0.6, alpha: 1).setFill()
                    context.fill(CGRect(origin: .zero, size: size))
                    for step in 0..<60 {
                        UIColor(hue: hue, saturation: 0.7, brightness: CGFloat((step * 37 + index) % 100) / 100, alpha: 0.6).setFill()
                        context.cgContext.fillEllipse(in: CGRect(
                            x: (step * 131 + index * 7) % 900, y: (step * 211 + index * 13) % 1400,
                            width: 120, height: 120))
                    }
                    ("#\(index)" as NSString).draw(
                        at: CGPoint(x: 80, y: 80),
                        withAttributes: [.font: UIFont.boldSystemFont(ofSize: 180), .foregroundColor: UIColor.white])
                }
                try? data.write(to: url)
            }
            return url.path
        }
    }
}

private nonisolated final class StressFetch: ArtworkFetch {
    private let files: Task<[String], Never>
    private let index: Int

    init(files: Task<[String], Never>, index: Int) {
        self.files = files
        self.index = index
    }

    func load() async throws -> String {
        let paths = await files.value
        try await Task.sleep(for: .milliseconds(Int.random(in: 30...80)))
        return paths[index]
    }

    // The sleep ends with the task that waits for it.
    func cancel() {}
}
#endif
