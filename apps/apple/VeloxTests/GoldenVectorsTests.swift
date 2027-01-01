import Foundation
import Testing
@testable import Velox
// The package splits the player out; the Xcode targets have it in VeloxPlayer.
#if canImport(VeloxPlayerLogic)
import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

private nonisolated struct SourceSetupVectors: Decodable {
    nonisolated struct LoginCase: Decodable {
        let is_smb: Bool
        let input: String
        let domain: String?
        let username: String?
    }
    nonisolated struct HostCase: Decodable {
        let address: String
        let host: String
    }
    nonisolated struct FingerprintCase: Decodable {
        let input: String
        let expected: String
    }
    nonisolated struct UnencryptedCase: Decodable {
        let is_webdav: Bool
        let address: String
        let expected: Bool
    }
    nonisolated struct FolderPickOp: Decodable {
        let path: String
        let picked: Bool
    }
    nonisolated struct FolderPicksCase: Decodable {
        let name: String
        let ops: [FolderPickOp]
        let expected: [String]
    }

    let login: [LoginCase]
    let host: [HostCase]
    let grouped_fingerprint: [FingerprintCase]
    let is_unencrypted: [UnencryptedCase]
    let folder_picks: [FolderPicksCase]
}

private nonisolated struct SpeedScaleVectors: Decodable {
    nonisolated struct HoldRateCase: Decodable { let current: Double; let expected: Double }
    nonisolated struct RateToDoubleCase: Decodable { let rate: Double; let expected: Double }
    nonisolated struct PositionToRateCase: Decodable { let position: Double; let expected: Double }
    nonisolated struct SliderToRateCase: Decodable { let fraction: Double; let expected: Double }
    nonisolated struct StepRateCase: Decodable { let rate: Double; let up: Bool; let expected: Double }
    nonisolated struct FormatRateCase: Decodable { let rate: Double; let expected: String }

    let hold_rate: [HoldRateCase]
    let rate_to_position: [RateToDoubleCase]
    let rate_to_slider: [RateToDoubleCase]
    let position_to_rate: [PositionToRateCase]
    let slider_to_rate: [SliderToRateCase]
    let step_rate: [StepRateCase]
    let format_rate: [FormatRateCase]
}

private nonisolated struct PlayerGestureVectors: Decodable {
    nonisolated struct ContextData: Decodable {
        let width: Double
        let height: Double
        let duration_ms: UInt64
        let position_ms: UInt64
        let rate: Double
        let controls_visible: Bool
        let locked: Bool
    }
    nonisolated struct ExpectedAction: Decodable {
        let type: String
        let seconds: Int?
        let total: Int?
        let rate: Double?
        let restore: Double?
        let target_ms: UInt64?
        let offset_ms: Int64?
        let delta: Double?
    }
    nonisolated struct StepData: Decodable {
        let op: String
        let x: Double?
        let y: Double?
        let at: Double
        let expected: [ExpectedAction]
    }
    nonisolated struct Scenario: Decodable {
        let name: String
        let context: ContextData
        let steps: [StepData]
    }

    let scenarios: [Scenario]
}

@Suite("Cross-platform golden vectors")
struct GoldenVectorsTests {
    private static func decodeVector<T: Decodable>(_ type: T.Type, name: String) throws -> T {
        let testFile = URL(fileURLWithPath: #filePath)
        let repoRoot = testFile
            .deletingLastPathComponent() // VeloxTests
            .deletingLastPathComponent() // apple
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repo root
        let url = repoRoot.appendingPathComponent("tests/vectors/\(name)")
        let data = try Data(contentsOf: url)
        return try JSONDecoder().decode(type, from: data)
    }

    @Test func sourceSetupRulesMatchGoldenVectors() throws {
        let vectors = try Self.decodeVector(SourceSetupVectors.self, name: "source_setup_rules.json")

        for item in vectors.login {
            let got = SourceSetupRules.login(kind: item.is_smb ? .smb : .webdav, username: item.input)
            #expect(got.domain == item.domain)
            #expect(got.username == item.username)
        }

        for item in vectors.host {
            #expect(SourceSetupRules.host(of: item.address) == item.host)
        }

        for item in vectors.grouped_fingerprint {
            #expect(SourceSetupRules.grouped(fingerprint: item.input) == item.expected)
        }

        for item in vectors.is_unencrypted {
            #expect(
                SourceSetupRules.isUnencrypted(kind: item.is_webdav ? .webdav : .smb, address: item.address)
                    == item.expected
            )
        }

        for item in vectors.folder_picks {
            var picks = FolderPicks()
            for op in item.ops {
                picks.set(op.path, picked: op.picked)
            }
            #expect(picks.paths.sorted() == item.expected.sorted())
        }
    }

    @Test func speedScaleMatchesGoldenVectors() throws {
        let vectors = try Self.decodeVector(SpeedScaleVectors.self, name: "speed_scale.json")

        for item in vectors.hold_rate {
            #expect(abs(SpeedScale.holdRate(current: item.current) - item.expected) < 1e-6)
        }
        for item in vectors.rate_to_position {
            #expect(abs(SpeedScale.position(of: item.rate) - item.expected) < 1e-5)
        }
        for item in vectors.position_to_rate {
            #expect(abs(SpeedScale.rate(at: item.position) - item.expected) < 1e-6)
        }
        for item in vectors.slider_to_rate {
            #expect(abs(SpeedScale.rate(at: item.fraction * 4 - 2) - item.expected) < 1e-6)
        }
        for item in vectors.step_rate {
            #expect(abs(SpeedScale.step(from: item.rate, up: item.up) - item.expected) < 1e-6)
        }
        for item in vectors.format_rate {
            #expect(SpeedScale.label(item.rate) == item.expected)
        }
    }

    @Test func playerGesturesMatchGoldenVectors() throws {
        let vectors = try Self.decodeVector(PlayerGestureVectors.self, name: "player_gestures.json")

        for scenario in vectors.scenarios {
            let ctx = PlayerGestureMachine.Context(
                width: scenario.context.width,
                height: scenario.context.height,
                durationMs: scenario.context.duration_ms,
                positionMs: scenario.context.position_ms,
                rate: scenario.context.rate,
                controlsVisible: scenario.context.controls_visible,
                locked: scenario.context.locked
            )
            var machine = PlayerGestureMachine()
            for step in scenario.steps {
                let actual: [PlayerGestureMachine.Action]
                switch step.op {
                case "down":
                    let pt = PlayerGestureMachine.Point(
                        x: try #require(step.x),
                        y: try #require(step.y)
                    )
                    actual = machine.down(pt, at: step.at, context: ctx)
                case "move":
                    let pt = PlayerGestureMachine.Point(
                        x: try #require(step.x),
                        y: try #require(step.y)
                    )
                    actual = machine.move(pt, at: step.at)
                case "up":
                    let pt = PlayerGestureMachine.Point(
                        x: try #require(step.x),
                        y: try #require(step.y)
                    )
                    actual = machine.up(pt, at: step.at)
                case "tick":
                    actual = machine.tick(at: step.at)
                case "cancel":
                    actual = machine.cancel()
                default:
                    Issue.record("Unknown gesture op: \(step.op)")
                    continue
                }

                #expect(actual.count == step.expected.count)
                for (got, exp) in zip(actual, step.expected) {
                    switch exp.type {
                    case "show_controls":
                        #expect(got == .showControls)
                    case "hide_controls":
                        #expect(got == .hideControls)
                    case "toggle_play_pause":
                        #expect(got == .togglePlayPause)
                    case "skip":
                        #expect(got == .skip(seconds: try #require(exp.seconds), total: try #require(exp.total)))
                    case "hold_began":
                        if case .holdBegan(let gotRate) = got {
                            #expect(abs(gotRate - (try #require(exp.rate))) < 1e-6)
                        } else {
                            Issue.record("Expected holdBegan, got \(got)")
                        }
                    case "hold_ended":
                        if case .holdEnded(let gotRestore) = got {
                            #expect(abs(gotRestore - (try #require(exp.restore))) < 1e-6)
                        } else {
                            Issue.record("Expected holdEnded, got \(got)")
                        }
                    case "seek_moved":
                        #expect(
                            got == .seekMoved(
                                targetMs: try #require(exp.target_ms),
                                offsetMs: try #require(exp.offset_ms)
                            )
                        )
                    case "seek_ended":
                        #expect(got == .seekEnded(targetMs: try #require(exp.target_ms)))
                    case "seek_cancelled":
                        #expect(got == .seekCancelled)
                    case "brightness_began":
                        #expect(got == .brightnessBegan)
                    case "brightness":
                        if case .brightness(let gotDelta) = got {
                            #expect(abs(gotDelta - (try #require(exp.delta))) < 1e-5)
                        } else {
                            Issue.record("Expected brightness, got \(got)")
                        }
                    case "volume_began":
                        #expect(got == .volumeBegan)
                    case "volume":
                        if case .volume(let gotDelta) = got {
                            #expect(abs(gotDelta - (try #require(exp.delta))) < 1e-5)
                        } else {
                            Issue.record("Expected volume, got \(got)")
                        }
                    case "reveal_unlock":
                        #expect(got == .revealUnlock)
                    default:
                        Issue.record("Unknown expected action type: \(exp.type)")
                    }
                }
            }
        }
    }
}
