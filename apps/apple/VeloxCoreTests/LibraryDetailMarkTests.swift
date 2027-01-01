import Foundation
import Testing
@testable import Velox

extension CoreSuite {
    @Suite struct LibraryDetailMark {
        /// What the button on a film's page does, against the real library.
        @MainActor
        @Test(.timeLimit(.minutes(5))) func markingAFilmWatchedAndTakingItBack() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let client = fixture.details
            let id = try #require(try await fixture.items()["Brass Orchard"]).id
            let model = MovieDetailModel(client: client, movieId: id)
            await model.loadIfNeeded()

            for watched in [true, false] {
                guard case .loaded(let shown) = model.state else {
                    Issue.record("the page is not loaded")
                    return
                }
                try await model.write(shown) { try await client.setMovieWatched(id: id, watched: watched) }
                // On the page, and for the next visit to it.
                guard case .loaded(let after) = model.state else {
                    Issue.record("the page is not loaded")
                    return
                }
                #expect((after.progress?.isEffectivelyWatched ?? false) == watched)
                let reread = try await client.fetchMovieDetail(id: id)
                #expect((reread.progress?.isEffectivelyWatched ?? false) == watched)
            }
        }
    }
}

extension CoreSuite {
    @Suite struct MetadataLanguage {
        @Test func aWrittenScriptWinsOverTheRegion() {
            #expect(CoreSettings.metadataLanguage(for: "zh-Hans-TW") == "zh-CN")
            #expect(CoreSettings.metadataLanguage(for: "zh-Hant-CN") == "zh-TW")
            #expect(CoreSettings.metadataLanguage(for: "zh-HK") == "zh-TW")
        }
    }
}
