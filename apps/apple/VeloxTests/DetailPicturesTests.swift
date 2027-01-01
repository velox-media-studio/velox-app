import Testing
@testable import Velox

struct DetailPicturesTests {
    @Test func onlyAPageWithNothingIsPlain() {
        #expect(DetailPictures(backdrop: false, poster: false).isPlain)
        #expect(!DetailPictures(backdrop: true, poster: false).isPlain)
        #expect(!DetailPictures(backdrop: false, poster: true).isPlain)
    }

    @Test func theTitleStartsAtTheTopWithoutABigPicture() {
        #expect(DetailPictures(backdrop: false, poster: false).titleAtTop)
        #expect(DetailPictures(backdrop: false, poster: true).titleAtTop)
        #expect(!DetailPictures(backdrop: true, poster: true).titleAtTop)
    }

    @Test func aSeasonWithoutAnyPictureHasNoBoxes() {
        #expect(!DetailPictures.showsEpisodeBoxes(stills: [false, false], backdrop: false))
        #expect(!DetailPictures.showsEpisodeBoxes(stills: [], backdrop: false))
        #expect(DetailPictures.showsEpisodeBoxes(stills: [false, true], backdrop: false))
        #expect(DetailPictures.showsEpisodeBoxes(stills: [false, false], backdrop: true))
    }

    @Test func aMissingStillIsTheBackdropOrTheNumber() {
        #expect(DetailPictures.episodePicture(still: true, backdrop: true) == .still)
        #expect(DetailPictures.episodePicture(still: false, backdrop: true) == .backdrop)
        #expect(DetailPictures.episodePicture(still: false, backdrop: false) == .number)
    }
}
