/// The languages a video's tracks are chosen by, the most wanted first.
public struct TrackLanguages: Equatable, Sendable {
    public var audio: [String]
    public var subtitle: [String]

    public nonisolated init(audio: [String] = [], subtitle: [String] = []) {
        self.audio = audio
        self.subtitle = subtitle
    }
}
