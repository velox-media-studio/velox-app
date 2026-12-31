import Foundation
import Testing
#if canImport(Velox)
@testable import Velox
#endif

/// Time that only moves when a test says so.
@MainActor
private final class TestClock {
    private struct Sleeper {
        var deadline: Duration
        var continuation: CheckedContinuation<Void, any Error>
    }

    private var now: Duration = .zero
    private var sleepers: [UUID: Sleeper] = [:]

    func sleep(_ duration: Duration) async throws {
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                if Task.isCancelled {
                    continuation.resume(throwing: CancellationError())
                } else {
                    sleepers[id] = Sleeper(deadline: now + duration, continuation: continuation)
                }
            }
        } onCancel: {
            Task { @MainActor in
                self.sleepers.removeValue(forKey: id)?.continuation.resume(throwing: CancellationError())
            }
        }
    }

    func advance(by duration: Duration) async {
        await runReadyTasks()
        now += duration
        for (id, sleeper) in sleepers where sleeper.deadline <= now {
            sleepers[id] = nil
            sleeper.continuation.resume()
        }
        await runReadyTasks()
    }
}

/// Lets the tasks that are ready run.
@MainActor
private func runReadyTasks() async {
    for _ in 0..<100 { await Task.yield() }
}

/// Answers by text, and can hold an answer back.
@MainActor
private final class ScriptedSearch: SearchClient {
    var queries: [SearchQuery] = []
    var answers: [String: SearchResults] = [:]
    var failing = false
    var held: Set<String> = []
    private var waiting: [String: CheckedContinuation<Void, Never>] = [:]

    func search(_ query: SearchQuery) async throws -> SearchResults {
        queries.append(query)
        if held.contains(query.text) {
            await withCheckedContinuation { waiting[query.text] = $0 }
        }
        if failing { throw LibraryError.unavailable }
        return answers[query.text] ?? SearchResults()
    }

    func release(_ text: String) {
        held.remove(text)
        waiting.removeValue(forKey: text)?.resume()
    }

    nonisolated func personWorks(id: UInt64) async throws -> [SearchMedia] { [] }
}

private func movie(_ id: UInt64, _ title: String) -> SearchMedia {
    SearchMedia(
        mediaType: .movie, mediaId: id, title: title, originalTitle: nil, year: nil, genres: [],
        poster: nil, progress: nil, nextUp: nil, watched: false, available: true, matchedPerson: nil)
}

private func found(_ title: String) -> SearchResults {
    var results = SearchResults()
    results.best = movie(1, title)
    return results
}

private func file(_ path: String) -> SearchFile {
    SearchFile(
        sourceId: 1, sourceName: "s", path: path, fileId: nil, isDirectory: false, sizeBytes: 1,
        owner: nil, available: true)
}

@MainActor
private func make(
    _ client: ScriptedSearch, defaults: UserDefaults? = nil
) -> (SearchModel, TestClock) {
    let clock = TestClock()
    return (SearchModel(client: client, pause: { try await clock.sleep($0) }, defaults: defaults), clock)
}

@MainActor
private func freshDefaults() -> UserDefaults {
    let name = "velox.search.tests.\(UUID().uuidString)"
    return UserDefaults(suiteName: name)!
}

@MainActor
struct SearchTests {
    @Test func asksOnlyAfterThePause() async {
        let client = ScriptedSearch()
        let (model, clock) = make(client)
        model.text = "fog"
        await clock.advance(by: .milliseconds(119))
        #expect(client.queries.isEmpty)
        await clock.advance(by: .milliseconds(1))
        #expect(client.queries.map(\.text) == ["fog"])
        #expect(client.queries.first?.limit == 20)
    }

    @Test func fastTypingAsksOnlyForTheLastText() async {
        let client = ScriptedSearch()
        let (model, clock) = make(client)
        for text in ["f", "fo", "fog"] {
            model.text = text
            await clock.advance(by: .milliseconds(50))
        }
        await clock.advance(by: .milliseconds(120))
        #expect(client.queries.map(\.text) == ["fog"])
        // Spaces around the words are not a new question.
        model.text = " fog "
        await clock.advance(by: .milliseconds(200))
        #expect(client.queries.count == 1)
    }

    @Test func aSlowOldAnswerDoesNotReplaceANewerOne() async {
        let client = ScriptedSearch()
        client.answers = ["a": found("old"), "ab": found("new")]
        client.held = ["a"]
        let (model, clock) = make(client)
        model.text = "a"
        await clock.advance(by: .milliseconds(120))
        model.text = "ab"
        await clock.advance(by: .milliseconds(120))
        #expect(model.results?.best?.title == "new")
        client.release("a")
        await runReadyTasks()
        #expect(model.results?.best?.title == "new")
        #expect(model.answeredText == "ab")
    }

    @Test func oldResultsStayAndTheSpinnerWaits() async {
        let client = ScriptedSearch()
        client.answers = ["a": found("first"), "ab": found("second")]
        let (model, clock) = make(client)
        model.text = "a"
        await clock.advance(by: .milliseconds(120))
        client.held = ["ab"]
        model.text = "ab"
        await clock.advance(by: .milliseconds(299))
        #expect(model.results?.best?.title == "first")
        #expect(!model.isSlow)
        await clock.advance(by: .milliseconds(1))
        #expect(model.isSlow)
        client.release("ab")
        await runReadyTasks()
        #expect(!model.isSlow)
        #expect(model.results?.best?.title == "second")
        model.text = ""
        #expect(model.results == nil && model.isIdle)
    }

    @Test func aFailureIsShownAndCanBeRetried() async {
        let client = ScriptedSearch()
        client.failing = true
        client.answers = ["a": found("x")]
        let (model, clock) = make(client)
        model.text = "a"
        await clock.advance(by: .milliseconds(120))
        #expect(model.failed && model.results == nil)
        client.failing = false
        model.retry()
        await runReadyTasks()
        #expect(!model.failed)
        #expect(model.results?.best?.title == "x")
    }

    @Test func composedLettersAreAskedAgainWithoutSpaces() async {
        let client = ScriptedSearch()
        client.answers = ["wugang": found("雾港")]
        let (model, clock) = make(client)
        model.text = "wu\u{2006}gang"
        await clock.advance(by: .milliseconds(120))
        #expect(client.queries.map(\.text) == ["wu\u{2006}gang", "wugang"])
        #expect(model.results?.best?.title == "雾港")
        // A real phrase that is found is not asked twice.
        client.answers["red eye"] = found("Red Eye")
        model.text = "red eye"
        await clock.advance(by: .milliseconds(120))
        #expect(client.queries.count == 3)
        #expect(SearchModel.joinedLetters("wu 2") == nil)
        #expect(SearchModel.joinedLetters("雾 gang") == nil)
        #expect(SearchModel.joinedLetters("wugang") == nil)
    }

    @Test func recentSearchesAreKeptOnlyWhenUsed() async {
        let client = ScriptedSearch()
        let defaults = freshDefaults()
        let (model, clock) = make(client, defaults: defaults)
        model.text = "typed only"
        await clock.advance(by: .milliseconds(120))
        #expect(model.recent.isEmpty)
        for number in 0..<12 {
            model.text = " word \(number) "
            model.record()
        }
        #expect(model.recent.count == 10)
        #expect(model.recent.first == "word 11")
        #expect(model.recent.last == "word 2")
        model.text = "word 5"
        model.record()
        #expect(model.recent.first == "word 5")
        #expect(model.recent.count == 10)
        model.remove("word 5")
        #expect(!model.recent.contains("word 5"))
        #expect(SearchModel(client: client, defaults: defaults).recent == model.recent)
        model.clearRecent()
        #expect(SearchModel(client: client, defaults: defaults).recent.isEmpty)
    }

    @Test func groupsComeInTheirOrderAndEmptyOnesAreLeftOut() {
        var results = SearchResults()
        results.people = SearchGroup(items: [SearchPerson(id: 1, name: "p", avatar: nil, workCount: 1)])
        results.files = SearchGroup(items: [file("f")])
        results.media = SearchGroup(items: [movie(2, "m")])
        results.best = movie(1, "b")
        results.here = SearchGroup(items: [file("h")])
        #expect(results.sections == [.here, .best, .media, .files, .people])
        #expect(results.rows.map(\.section) == results.sections)
    }

    @Test func moreAsksForTheWholeGroup() async throws {
        let client = ScriptedSearch()
        var long = SearchResults()
        long.files = SearchGroup(items: [file("a"), file("b")], hasMore: true)
        client.answers = ["wugang": long]
        let (model, clock) = make(client)
        model.text = "wu gang"
        await clock.advance(by: .milliseconds(120))
        let page = try await model.more(.files)
        #expect(client.queries.last?.limit == 200)
        #expect(client.queries.last?.text == "wugang")
        #expect(page.rows.count == 2)
        #expect(page.truncated)
    }

    @Test func theFolderIsPassedOnAsTheScope() async {
        let client = ScriptedSearch()
        let (model, clock) = make(client)
        let scope = SearchScope(sourceId: 3, folder: "Movies")
        model.enter(scope: scope, name: "Movies")
        model.text = "a"
        await clock.advance(by: .milliseconds(120))
        #expect(client.queries.last?.scope == scope)
        #expect(model.answeredScopeName == "Movies")
        // Coming from elsewhere asks again without it.
        model.enter(scope: nil, name: nil)
        await runReadyTasks()
        #expect(client.queries.last?.scope == nil)
        #expect(model.answeredScopeName == nil)
    }

    @Test func returnOpensTheTopRowOfTheCurrentText() async {
        let client = ScriptedSearch()
        var two = found("top")
        two.files = SearchGroup(items: [file("f")])
        client.answers = ["a": two]
        let (model, _) = make(client)
        // Return before the pause is over does not open a stale row.
        model.text = "a"
        let target = await model.submit(opensTop: true)
        #expect(target == .media(movie(1, "top")))
        #expect(model.recent == ["a"])
        model.move(by: 1)
        model.move(by: 1)
        #expect(await model.submit(opensTop: true) == .file(file("f")))
        #expect(!model.escape())
        #expect(model.text.isEmpty)
        #expect(model.escape())
    }

    @Test func theSearchKeyOnlyRemembersUnlessARowIsPicked() async {
        let rows = [SearchRow(section: .files, target: .file(file("a"))),
                    SearchRow(section: .files, target: .file(file("b")))]
        #expect(SearchModel.returnTarget(rows: rows, selection: nil, opensTop: false) == nil)
        #expect(SearchModel.returnTarget(rows: rows, selection: nil, opensTop: true) == .file(file("a")))
        #expect(SearchModel.returnTarget(rows: rows, selection: rows[1].id, opensTop: false) == .file(file("b")))

        let client = ScriptedSearch()
        client.answers = ["a": found("top")]
        let (model, _) = make(client)
        model.text = "a"
        #expect(await model.submit(opensTop: false) == nil)
        #expect(model.recent == ["a"])
    }

    @Test func aChangeDuringAQueryIsAskedAboutAfterwards() async {
        let client = ScriptedSearch()
        client.held = ["a"]
        let (model, clock) = make(client)
        model.text = "a"
        await clock.advance(by: SearchModel.debounce)
        model.refresh()
        model.refresh()
        #expect(client.queries.count == 1)
        client.answers = ["a": found("late")]
        client.release("a")
        await runReadyTasks()
        await clock.advance(by: SearchModel.debounce)
        #expect(client.queries.count == 2)
        #expect(model.results?.best?.title == "late")
    }

    @Test func theSidebarListsOnlyCategoriesWithTitles() {
        var overview = LibraryOverview(hasSources: true)
        overview.allCount = 5
        overview.movieCount = 3
        overview.animationCount = 2
        #expect(overview.sidebarCategories == [.movie, .animation])
        #expect(overview.sidebarCategories.map(overview.count) == [3, 2])
    }
}
