/// What pictures a film or show page has to draw, which decides its layout.
struct DetailPictures: Equatable {
    var backdrop: Bool
    var poster: Bool

    /// Nothing to draw behind the page: one background from edge to edge.
    var isPlain: Bool { !backdrop && !poster }

    /// Without a big picture the title has nothing to sit under, so the side by
    /// side columns start at the top.
    var titleAtTop: Bool { !backdrop }

    /// What stands in the picture box of one episode.
    enum EpisodePicture: Equatable {
        case still, backdrop, number
    }

    static func episodePicture(still: Bool, backdrop: Bool) -> EpisodePicture {
        if still { return .still }
        return backdrop ? .backdrop : .number
    }

    /// A season with nothing to show in any box has rows without boxes.
    static func showsEpisodeBoxes(stills: [Bool], backdrop: Bool) -> Bool {
        backdrop || stills.contains(true)
    }
}
