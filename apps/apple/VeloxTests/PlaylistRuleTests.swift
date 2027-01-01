import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the player's list")
struct PlaylistRuleTests {
    private func text(_ key: String) -> String {
        [
            "comma": ", ", "list.part": "Part %lld", "list.episode.titled": "%1$@. %2$@",
            "list.episode.number": "Episode %@", "list.season": "Season %lld", "list.specials": "Specials",
            "list.watched": "Watched", "list.pickOnly": "plays only when picked",
            "list.count.episodes": "%lld episodes", "list.count.items": "%lld items",
        ][key] ?? key
    }

    private func title(_ kind: PlaylistItem.Kind) -> String { PlaylistRules.title(kind, text: text) }

    private func detail(_ item: PlaylistItem, seasons: Bool = false) -> String {
        PlaylistRules.detail(item, severalSeasons: seasons, text: text) { "\($0 / 60_000) min" }
    }

    private func episode(_ season: UInt32, _ number: UInt32, end: UInt32? = nil, _ title: String = "")
        -> PlaylistItem.Kind
    {
        .episode(season: season, number: number, end: end, title: title)
    }

    @Test func titles() {
        #expect(title(episode(1, 3, "Harbor")) == "3. Harbor")
        #expect(title(episode(1, 3)) == "Episode 3")
        #expect(title(episode(1, 3, end: 4, "Harbor")) == "3–4. Harbor")
        #expect(title(episode(1, 3, end: 4)) == "Episode 3–4")
        #expect(title(episode(1, 3, end: 3)) == "Episode 3")
        #expect(title(.movie(title: "Film", part: 2)) == "Part 2")
        #expect(title(.movie(title: "Film", part: nil)) == "Film")
        #expect(title(.file(name: "a.mkv")) == "a.mkv")
    }

    @Test func smallText() {
        let item = PlaylistItem(kind: episode(2, 1), durationMs: 120_000)
        #expect(detail(item) == "2 min")
        #expect(detail(item, seasons: true) == "Season 2, 2 min")
        #expect(detail(PlaylistItem(kind: episode(1, 1), durationMs: 120_000, watched: true)) == "Watched")
        #expect(detail(PlaylistItem(kind: .file(name: "a"))) == "")
        #expect(detail(PlaylistItem(kind: .file(name: "a"), durationMs: 0)) == "")
        #expect(detail(PlaylistItem(kind: .file(name: "a"), picksOnly: true)) == "plays only when picked")
        #expect(
            detail(PlaylistItem(kind: .file(name: "a"), durationMs: 60_000, picksOnly: true))
                == "1 min, plays only when picked")
        #expect(detail(PlaylistItem(kind: episode(0, 1)), seasons: true) == "Specials")
    }

    @Test func seasons() {
        #expect(!PlaylistRules.spansSeasons([episode(1, 1), episode(1, 2)]))
        #expect(PlaylistRules.spansSeasons([episode(1, 9), episode(2, 1)]))
        #expect(!PlaylistRules.spansSeasons([.file(name: "a")]))
    }

    @Test func whatThePanelOffers() {
        #expect(PlaylistRules.sections(total: 0, hasChapters: false) == [])
        #expect(PlaylistRules.sections(total: 1, hasChapters: true) == [.chapters])
        #expect(PlaylistRules.sections(total: 2, hasChapters: false) == [.playlist])
        #expect(PlaylistRules.sections(total: 2, hasChapters: true) == [.playlist, .chapters])
        #expect(PlaylistRules.tabKey([.playlist]) == "tab.playlist")
        #expect(PlaylistRules.tabKey([.chapters]) == "tab.chapters")
        #expect(PlaylistRules.tabKey([.playlist, .chapters]) == "tab.list")
        #expect(PlaylistRules.nextKey(isEpisode: true) == "next.episode")
        #expect(PlaylistRules.nextKey(isEpisode: false) == "next.item")
        #expect(!PlaylistRules.hasList(total: 1))
    }

    @Test func onlyAShortListIsRearranged() {
        #expect(!PlaylistRules.canDrag(count: 1))
        #expect(PlaylistRules.canDrag(count: 100))
        #expect(!PlaylistRules.canDrag(count: 101))
        #expect(PlaylistRules.note(.folder, count: 3, text: text) == "list.note.folder")
        #expect(PlaylistRules.note(.show, count: 3, text: text) == "list.note.drag")
        #expect(PlaylistRules.note(.show, count: 101, text: text) == "101 episodes")
        #expect(PlaylistRules.note(.folder, count: 101, text: text) == "101 items")
    }

    @Test func theIndexCountsWithTheRowTakenOut() {
        #expect(PlaylistRules.moveIndex(from: 0, to: 3) == 2)
        #expect(PlaylistRules.moveIndex(from: 2, to: 0) == 0)
        #expect(PlaylistRules.moveIndex(from: 1, to: 1) == nil)
        #expect(PlaylistRules.moveIndex(from: 1, to: 2) == nil)
    }

    @Test func aMoveShowsAtOnceAndTheCoresListWins() {
        var order = PlaylistOrder()
        let core = ["a", "b", "c"]
        let move = order.move(core, from: 0, to: 3, pressed: "a", playing: "a")
        #expect(move == PlaylistOrder.Move(key: "a", index: 2))
        #expect(order.shown(core) == ["b", "c", "a"])
        order.follow(core)
        #expect(order.shown(core) == ["b", "c", "a"])
        order.follow(["b", "c", "a"])
        #expect(order.shown(["b", "c", "a"]) == ["b", "c", "a"])
        // The old list again is the core's word, not ours to override.
        #expect(order.shown(core) == core)
    }

    @Test func aRefusedMoveGoesBack() {
        var order = PlaylistOrder()
        let core = ["a", "b", "c"]
        _ = order.move(core, from: 2, to: 0, pressed: nil, playing: "a")
        #expect(order.shown(core) == ["c", "a", "b"])
        order.failed()
        #expect(order.shown(core) == core)
    }

    @Test func aSecondMoveBuildsOnTheFirst() {
        var order = PlaylistOrder()
        let core = ["a", "b", "c"]
        _ = order.move(core, from: 0, to: 3, pressed: nil, playing: nil)
        let second = order.move(core, from: 0, to: 2, pressed: nil, playing: nil)
        #expect(second == PlaylistOrder.Move(key: "b", index: 1))
        #expect(order.shown(core) == ["c", "b", "a"])
    }

    @Test func aDragAcrossAChangeOfItemIsDropped() {
        var order = PlaylistOrder()
        let core = ["a", "b", "c"]
        #expect(order.move(core, from: 0, to: 3, pressed: "a", playing: "b") == nil)
        #expect(order.shown(core) == core)
        #expect(order.move(core, from: 5, to: 0, pressed: nil, playing: nil) == nil)
    }
}
