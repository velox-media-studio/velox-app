#!/usr/bin/swift
// Generates deterministic AVFoundation test clips and Chinese subtitles.
// Usage: swift scripts/gen-test-media.swift --out <directory> [--perf]
import AVFoundation
import AudioToolbox
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

struct ClipSpec {
    let name: String
    let width: Int
    let height: Int
    let codec: String // "h264" or "hevc10"
    let rotated90: Bool
    let seconds: Double
    let fps: Int32
    let includePerf: Bool
}

let arguments = CommandLine.arguments
func value(after flag: String) -> String? {
    guard let i = arguments.firstIndex(of: flag), arguments.indices.contains(i + 1) else { return nil }
    return arguments[i + 1]
}

let outURL = URL(fileURLWithPath: value(after: "--out") ?? "./test-media", isDirectory: true)
let includePerf = arguments.contains("--perf")
let fps: Int32 = Int32(value(after: "--fps") ?? "24") ?? 24
let seconds: Double = Double(value(after: "--seconds") ?? "8") ?? 8
try FileManager.default.createDirectory(at: outURL, withIntermediateDirectories: true)

enum GenError: Error, CustomStringConvertible {
    case message(String)
    var description: String { switch self { case .message(let m): return m } }
}

let colors: [(r: UInt8, g: UInt8, b: UInt8)] = [
    (255, 0, 0),     // top-left red
    (0, 255, 0),     // top-right green
    (0, 0, 255),     // bottom-left blue
    (255, 255, 0),   // bottom-right yellow
]
let background = (r: UInt8(24), g: UInt8(24), b: UInt8(24))

struct Rect {
    var x: Int
    var y: Int
    var w: Int
    var h: Int
    var color: (r: UInt8, g: UInt8, b: UInt8)
}

func displayRects(width: Int, height: Int, frame: Int, fps: Int32, totalFrames: Int, rotated90: Bool) -> [Rect] {
    var rects: [Rect] = []
    let cornerW = max(96, width / 12)
    let cornerH = max(96, height / 12)
    if rotated90 {
        // Display is width x height = 1080 x 1920; encoded size is height x width.
        // The caller supplies display dimensions in `width`/`height`.
    }
    // Corners in display coordinates.
    rects.append(Rect(x: 0, y: 0, w: cornerW, h: cornerH, color: colors[0]))
    rects.append(Rect(x: width - cornerW, y: 0, w: cornerW, h: cornerH, color: colors[1]))
    rects.append(Rect(x: 0, y: height - cornerH, w: cornerW, h: cornerH, color: colors[2]))
    rects.append(Rect(x: width - cornerW, y: height - cornerH, w: cornerW, h: cornerH, color: colors[3]))

    // Center 4x3 bit grid encodes the frame number in binary (LSB first).
    let shortSide = min(width, height)
    let block = max(24, shortSide / 18)
    let gap = max(4, block / 8)
    let gridW = 4 * block + 3 * gap
    let gridH = 3 * block + 2 * gap
    let originX = (width - gridW) / 2
    let originY = (height - gridH) / 2
    let quiet = max(8, block / 2)
    rects.append(Rect(
        x: originX - quiet,
        y: originY - quiet,
        w: gridW + quiet * 2,
        h: gridH + quiet * 2,
        color: (0, 0, 0)
    ))
    let encoded = frame % 4096
    for bit in 0..<12 {
        let col = bit % 4
        let row = bit / 4
        let isOne = ((encoded >> bit) & 1) == 1
        let x = originX + col * (block + gap)
        let y = originY + row * (block + gap)
        rects.append(Rect(x: x, y: y, w: block, h: block, color: isOne ? (255, 255, 255) : (0, 0, 0)))
    }
    _ = fps
    _ = totalFrames
    return rects
}

func encodedRects(width: Int, height: Int, frame: Int, rotated90: Bool) -> [Rect] {
    let displayW = rotated90 ? height : width
    let displayH = rotated90 ? width : height
    let rects = displayRects(width: displayW, height: displayH, frame: frame, fps: fps, totalFrames: 0, rotated90: rotated90)
    guard rotated90 else { return rects }
    // Preferred transform for the 90° clip is [0 1 -1 0 1080 0]:
    // display (x', y') = (encodedH - y, x).
    // So display rect (dx, dy, dw, dh) -> encoded x = dy, y = encodedH - (dx + dw), w = dh, h = dw.
    return rects.map { r in
        Rect(x: r.y, y: height - (r.x + r.w), w: r.h, h: r.w, color: r.color)
    }
}

func fillBGRA(_ buffer: CVPixelBuffer, rects: [Rect], width: Int, height: Int) {
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    guard let base = CVPixelBufferGetBaseAddress(buffer) else { return }
    let stride = CVPixelBufferGetBytesPerRow(buffer)
    let ptr = base.assumingMemoryBound(to: UInt8.self)
    // Fill background with 4-byte pattern.
    for y in 0..<height {
        let row = ptr + y * stride
        var x = 0
        while x < width {
            row[x * 4] = background.b
            row[x * 4 + 1] = background.g
            row[x * 4 + 2] = background.r
            row[x * 4 + 3] = 255
            x += 1
        }
    }
    for rect in rects {
        let x0 = max(0, rect.x)
        let y0 = max(0, rect.y)
        let x1 = min(width, rect.x + rect.w)
        let y1 = min(height, rect.y + rect.h)
        if x1 <= x0 || y1 <= y0 { continue }
        for y in y0..<y1 {
            let row = ptr + y * stride
            var x = x0
            while x < x1 {
                row[x * 4] = rect.color.b
                row[x * 4 + 1] = rect.color.g
                row[x * 4 + 2] = rect.color.r
                row[x * 4 + 3] = 255
                x += 1
            }
        }
    }
}

func fillYUV10(_ buffer: CVPixelBuffer, rects: [Rect], width: Int, height: Int) {
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    guard let yBase = CVPixelBufferGetBaseAddressOfPlane(buffer, 0),
          let cbcrBase = CVPixelBufferGetBaseAddressOfPlane(buffer, 1) else { return }
    let yStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
    let cStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 1)
    let yPtr = yBase.assumingMemoryBound(to: UInt16.self)
    let cPtr = cbcrBase.assumingMemoryBound(to: UInt16.self)

    func yuv(_ c: (r: UInt8, g: UInt8, b: UInt8)) -> (Int, Int, Int) {
        let r = Double(c.r) / 255.0
        let g = Double(c.g) / 255.0
        let b = Double(c.b) / 255.0
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b
        let cb = (b - luma) / 1.8556
        let cr = (r - luma) / 1.5748
        // 10-bit video range: Y 64..940, Cb/Cr 64..960 with 512 neutral.
        let yv = Int((64.0 + luma * 876.0).rounded())
        let cbv = Int((512.0 + cb * 896.0).rounded())
        let crv = Int((512.0 + cr * 896.0).rounded())
        return (min(1023, max(0, yv)), min(1023, max(0, cbv)), min(1023, max(0, crv)))
    }

    func fillRegion(_ rect: Rect) {
        let x0 = max(0, rect.x)
        let y0 = max(0, rect.y)
        let x1 = min(width, rect.x + rect.w)
        let y1 = min(height, rect.y + rect.h)
        if x1 <= x0 || y1 <= y0 { return }
        let (yVal, cbVal, crVal) = yuv(rect.color)
        let y16 = UInt16(yVal << 6)
        let cb16 = UInt16(cbVal << 6)
        let cr16 = UInt16(crVal << 6)
        var y = y0
        while y < y1 {
            let row = yPtr + (y * yStride) / 2
            var x = x0
            while x < x1 {
                row[x] = y16
                x += 1
            }
            y += 1
        }
        var cy = y0 / 2
        let cy1 = (y1 + 1) / 2
        while cy < cy1 {
            let row = cPtr + (cy * cStride) / 2
            var cx = x0 / 2
            let cx1 = (x1 + 1) / 2
            while cx < cx1 {
                row[cx * 2] = cb16
                row[cx * 2 + 1] = cr16
                cx += 1
            }
            cy += 1
        }
    }

    // Background fill.
    fillRegion(Rect(x: 0, y: 0, w: width, h: height, color: background))
    for rect in rects { fillRegion(rect) }
}

func makeWriter(writer: AVAssetWriter, spec: ClipSpec, width: Int, height: Int) throws -> (AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor) {
    let settings: [String: Any]
    if spec.codec == "h264" {
        settings = [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: 8_000_000,
                AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
                AVVideoMaxKeyFrameIntervalKey: Int(fps),
            ],
        ]
    } else {
        settings = [
            AVVideoCodecKey: AVVideoCodecType.hevc,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: spec.includePerf ? 18_000_000 : 10_000_000,
                AVVideoProfileLevelKey: kVTProfileLevel_HEVC_Main10_AutoLevel as String,
                AVVideoMaxKeyFrameIntervalKey: Int(fps),
                AVVideoExpectedSourceFrameRateKey: Int(fps),
            ],
            AVVideoColorPropertiesKey: [
                AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
            ],
        ]
    }
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
    input.expectsMediaDataInRealTime = false
    if spec.rotated90 {
        // 90° rotation tag: encoded 1920x1080, displayed 1080x1920 portrait.
        input.transform = CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: CGFloat(height), ty: 0)
    }
    let pixelFormat: OSType = spec.codec == "h264"
        ? kCVPixelFormatType_32BGRA
        : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange
    let attributes: [String: Any] = [
        kCVPixelBufferPixelFormatTypeKey as String: pixelFormat,
        kCVPixelBufferWidthKey as String: width,
        kCVPixelBufferHeightKey as String: height,
        kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
    ]
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(
        assetWriterInput: input,
        sourcePixelBufferAttributes: attributes
    )
    guard writer.canAdd(input) else { throw GenError.message("cannot add video input") }
    writer.add(input)
    return (input, adaptor)
}

func writeVideoOnly(url: URL, spec: ClipSpec, encodedWidth: Int, encodedHeight: Int, frameCount: Int) throws {
    try? FileManager.default.removeItem(at: url)
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let (input, adaptor) = try makeWriter(writer: writer, spec: spec, width: encodedWidth, height: encodedHeight)
    guard writer.startWriting() else {
        throw GenError.message("startWriting failed: \(writer.error?.localizedDescription ?? "unknown")")
    }
    writer.startSession(atSourceTime: .zero)
    let queue = DispatchQueue(label: "gen-test-media.writer")
    let done = DispatchSemaphore(value: 0)
    var failure: String?
    var index = 0
    var reusable: CVPixelBuffer?
    input.requestMediaDataWhenReady(on: queue) {
        while input.isReadyForMoreMediaData {
            if index >= frameCount {
                input.markAsFinished()
                done.signal()
                return
            }
            autoreleasepool {
                var pixelBuffer: CVPixelBuffer?
                if spec.includePerf, let reusable {
                    pixelBuffer = reusable
                } else {
                    CVPixelBufferCreate(
                        kCFAllocatorDefault,
                        encodedWidth,
                        encodedHeight,
                        spec.codec == "h264"
                            ? kCVPixelFormatType_32BGRA
                            : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
                        [
                            kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
                        ] as CFDictionary,
                        &pixelBuffer
                    )
                    if spec.includePerf { reusable = pixelBuffer }
                }
                guard let pb = pixelBuffer else {
                    failure = "failed to create pixel buffer"
                    input.markAsFinished()
                    done.signal()
                    return
                }
                if spec.includePerf {
                    // Perf clip only needs a valid 4K 10-bit picture; reuse frame 0.
                    if index == 0 {
                        let rects = encodedRects(width: encodedWidth, height: encodedHeight, frame: 0, rotated90: spec.rotated90)
                        fillYUV10(pb, rects: rects, width: encodedWidth, height: encodedHeight)
                    }
                } else {
                    let rects = encodedRects(width: encodedWidth, height: encodedHeight, frame: index, rotated90: spec.rotated90)
                    if spec.codec == "h264" {
                        fillBGRA(pb, rects: rects, width: encodedWidth, height: encodedHeight)
                    } else {
                        fillYUV10(pb, rects: rects, width: encodedWidth, height: encodedHeight)
                    }
                }
                let pts = CMTime(value: CMTimeValue(index), timescale: fps)
                if !adaptor.append(pb, withPresentationTime: pts) {
                    failure = "append failed at frame \(index): \(writer.error?.localizedDescription ?? "unknown")"
                    input.markAsFinished()
                    done.signal()
                    return
                }
            }
            index += 1
        }
    }
    done.wait()
    if let failure {
        writer.cancelWriting()
        throw GenError.message(failure)
    }
    let finished = DispatchSemaphore(value: 0)
    writer.finishWriting { finished.signal() }
    finished.wait()
    if writer.status != .completed {
        throw GenError.message("finishWriting failed: \(writer.error?.localizedDescription ?? "unknown")")
    }
}

func writeTone(url: URL, seconds: Double, frequency: Double) throws {
    try? FileManager.default.removeItem(at: url)
    let sampleRate = 44100.0
    guard let format = AVAudioFormat(standardFormatWithSampleRate: sampleRate, channels: 1) else {
        throw GenError.message("audio format")
    }
    let file = try AVAudioFile(forWriting: url, settings: format.settings)
    let totalFrames = AVAudioFrameCount(seconds * sampleRate)
    let chunk: AVAudioFrameCount = 44100
    var written: AVAudioFrameCount = 0
    while written < totalFrames {
        let count = min(chunk, totalFrames - written)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count) else {
            throw GenError.message("audio buffer")
        }
        buffer.frameLength = count
        let samples = buffer.floatChannelData![0]
        for i in 0..<Int(count) {
            let t = Double(written + AVAudioFrameCount(i)) / sampleRate
            // Quiet sine; tests always mute playback.
            samples[i] = Float(sin(2.0 * .pi * frequency * t) * 0.05)
        }
        try file.write(from: buffer)
        written += count
    }
}

func compose(videoOnly: URL, audio1: URL, audio2: URL, output: URL, transform: CGAffineTransform?) throws {
    try? FileManager.default.removeItem(at: output)
    let videoAsset = AVURLAsset(url: videoOnly)
    let a1 = AVURLAsset(url: audio1)
    let a2 = AVURLAsset(url: audio2)
    let composition = AVMutableComposition()
    guard let vSrc = videoAsset.tracks(withMediaType: .video).first,
          let vDst = composition.addMutableTrack(withMediaType: .video, preferredTrackID: kCMPersistentTrackID_Invalid) else {
        throw GenError.message("video tracks")
    }
    let duration = videoAsset.duration
    try vDst.insertTimeRange(CMTimeRange(start: .zero, duration: duration), of: vSrc, at: .zero)
    if let transform {
        vDst.preferredTransform = transform
    } else {
        vDst.preferredTransform = vSrc.preferredTransform
    }
    for audioAsset in [a1, a2] {
        guard let aSrc = audioAsset.tracks(withMediaType: .audio).first,
              let aDst = composition.addMutableTrack(withMediaType: .audio, preferredTrackID: kCMPersistentTrackID_Invalid) else {
            throw GenError.message("audio tracks")
        }
        let range = CMTimeRange(start: .zero, duration: CMTimeMinimum(duration, audioAsset.duration))
        try aDst.insertTimeRange(range, of: aSrc, at: .zero)
    }
    guard let exporter = AVAssetExportSession(asset: composition, presetName: AVAssetExportPresetPassthrough) else {
        throw GenError.message("export session")
    }
    exporter.outputURL = output
    exporter.outputFileType = .mov
    exporter.shouldOptimizeForNetworkUse = false
    let semaphore = DispatchSemaphore(value: 0)
    exporter.exportAsynchronously { semaphore.signal() }
    semaphore.wait()
    if exporter.status != .completed {
        throw GenError.message("export failed: \(exporter.error?.localizedDescription ?? "unknown")")
    }
}

func generateClip(_ spec: ClipSpec) throws {
    let encodedW = (spec.rotated90 ? spec.height : spec.width) / 2 * 2
    let encodedH = (spec.rotated90 ? spec.width : spec.height) / 2 * 2
    let frameCount = Int((spec.seconds * Double(spec.fps)).rounded())
    let temp = outURL.appendingPathComponent(".tmp-\(spec.name)", isDirectory: true)
    try? FileManager.default.removeItem(at: temp)
    try FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: temp) }
    let videoOnly = temp.appendingPathComponent("video.mov")
    let audio1 = temp.appendingPathComponent("a1.caf")
    let audio2 = temp.appendingPathComponent("a2.caf")
    try writeVideoOnly(url: videoOnly, spec: spec, encodedWidth: encodedW, encodedHeight: encodedH, frameCount: frameCount)
    try writeTone(url: audio1, seconds: spec.seconds, frequency: 330)
    try writeTone(url: audio2, seconds: spec.seconds, frequency: 660)
    let output = outURL.appendingPathComponent("\(spec.name).mov")
    let transform: CGAffineTransform? = spec.rotated90
        ? CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: CGFloat(encodedH), ty: 0)
        : nil
    try compose(videoOnly: videoOnly, audio1: audio1, audio2: audio2, output: output, transform: transform)
    print("generated \(output.lastPathComponent) (\(spec.width)x\(spec.height), \(spec.codec), frames=\(frameCount), fps=\(spec.fps))")
}

let perfOnly = arguments.contains("--perf-only")
let baseSpecs: [ClipSpec] = [
    ClipSpec(name: "h264_1080p", width: 1920, height: 1080, codec: "h264", rotated90: false, seconds: seconds, fps: fps, includePerf: false),
    ClipSpec(name: "hevc10_1080p", width: 1920, height: 1080, codec: "hevc10", rotated90: false, seconds: seconds, fps: fps, includePerf: false),
    ClipSpec(name: "portrait_90", width: 1080, height: 1920, codec: "h264", rotated90: true, seconds: seconds, fps: fps, includePerf: false),
    ClipSpec(name: "ratio_4_3", width: 1440, height: 1080, codec: "h264", rotated90: false, seconds: seconds, fps: fps, includePerf: false),
]
if !perfOnly {
    for spec in baseSpecs {
        try generateClip(spec)
    }
}
if includePerf || perfOnly {
    let perf = ClipSpec(name: "perf4k_hevc10_60s", width: 3840, height: 2160, codec: "hevc10", rotated90: false, seconds: 60, fps: fps, includePerf: true)
    try generateClip(perf)
}
if perfOnly {
    print("perf test media written to \(outURL.path)")
    exit(0)
}

// Chinese SRT and ASS companion subtitles for the 1080p H.264 clip.
let srt = """
1
00:00:00,000 --> 00:00:03,000
你好，世界 · 中文字幕

2
00:00:03,000 --> 00:00:07,000
第二句字幕 播放正常

3
00:00:07,000 --> 00:00:09,000
第三句字幕 字幕演示

"""
let ass = """
[Script Info]
Title: Velox Test Subtitles
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Hiragino Sans,64,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,0,2,40,40,60,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:03.00,Default,,0,0,0,,{\\b1}你好世界 ASS 字幕演示{\\b0}
Dialogue: 0,0:00:03.00,0:00:07.00,Default,,0,0,0,,第二句 ASS 字幕
Dialogue: 0,0:00:07.00,0:00:09.00,Default,,0,0,0,,第三句 ASS 字幕演示
"""
try srt.write(to: outURL.appendingPathComponent("h264_1080p.zh-Hans.srt"), atomically: true, encoding: .utf8)
try ass.write(to: outURL.appendingPathComponent("h264_1080p.zh-Hans.ass"), atomically: true, encoding: .utf8)

let manifest: [String: Any] = [
    "fps": fps,
    "seconds": seconds,
    "clips": [
        ["name": "h264_1080p", "file": "h264_1080p.mov", "width": 1920, "height": 1080, "codec": "h264", "rotated": false],
        ["name": "hevc10_1080p", "file": "hevc10_1080p.mov", "width": 1920, "height": 1080, "codec": "hevc10", "rotated": false],
        ["name": "portrait_90", "file": "portrait_90.mov", "width": 1080, "height": 1920, "codec": "h264", "rotated": true],
        ["name": "ratio_4_3", "file": "ratio_4_3.mov", "width": 1440, "height": 1080, "codec": "h264", "rotated": false],
    ],
]
if let data = try? JSONSerialization.data(withJSONObject: manifest, options: [.prettyPrinted, .sortedKeys]) {
    try data.write(to: outURL.appendingPathComponent("manifest.json"))
}
print("test media written to \(outURL.path)")
