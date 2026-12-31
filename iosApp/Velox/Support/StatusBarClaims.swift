// Which page has the say on the status bar.

/// Pages on screen, the last one to appear on top. A page that leaves takes
/// back only its own claim: it goes after the next page has already appeared.
nonisolated struct StatusBarClaims<Style> {
    private var claims: [(page: Int, style: Style)] = []

    var top: Style? { claims.last?.style }

    mutating func appear(_ page: Int, _ style: Style) {
        disappear(page)
        claims.append((page, style))
    }

    /// A page changing its mind keeps its place.
    mutating func change(_ page: Int, _ style: Style) {
        guard let index = claims.firstIndex(where: { $0.page == page }) else { return }
        claims[index].style = style
    }

    mutating func disappear(_ page: Int) {
        claims.removeAll { $0.page == page }
    }
}
