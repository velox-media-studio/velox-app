// Shortening file names, how tall a long folder's rows are, empty files and
// the hint lines. Foundation only.
import Foundation
import Testing
@testable import Velox

/// A stand-in for measuring: so many characters fit.
private func shortened(_ name: String, to room: Int) -> String {
    FileNameParts(name).shortened { $0.count <= room }
}

@Suite("Shortened file names")
struct ShortenedNameTests {
    private nonisolated static let episodes = [
        "[字幕组] 在漫长冬天尽头等待第一班渡船的人们 - 08 [1080p][HEVC 10bit][简繁内封].mkv",
        "The.Seventh.Signal.S01E02.2160p.WEB-DL.DV.DDP5.1.Atmos.H.265.mkv",
    ]

    @Test(arguments: episodes)
    func theEpisodeAndExtensionStayAtAnyWidth(name: String) {
        let parts = FileNameParts(name)
        for room in 0...name.count {
            let text = shortened(name, to: room)
            #expect(text.contains(parts.key), "\(room)")
            #expect(text.hasSuffix(".mkv"), "\(room)")
        }
        #expect(shortened(name, to: name.count) == name)
    }

    @Test func theReleaseTextGivesWayBeforeTheTitle() {
        let name = "Signal.S01E02.2160p.WEB-DL.mkv"
        #expect(shortened(name, to: 22) == "Signal.S01E02.216….mkv")
        #expect(shortened(name, to: 17) == "Sig…l.S01E02….mkv")
    }

    @Test func aNameWithoutAnEpisodeLosesItsMiddle() {
        let first = "A very long title about the sea and its lights (Part 1).mkv"
        let second = "A very long title about the sea and its lights (Part 2).mkv"
        let cut = shortened(first, to: 30)
        #expect(cut.count == 30)
        #expect(cut.hasPrefix("A very long"))
        #expect(cut.hasSuffix("hts (Part 1).mkv"))
        #expect(cut != shortened(second, to: 30))
    }

    @Test(arguments: [
        "没有扩展名的一个特别特别长的全是中文的名字没有扩展名的一个名字",
        "Supercalifragilisticexpialidocioussupercalifragilistic",
        "短.mkv",
    ])
    func anyNameFitsOrIsAsShortAsItGets(name: String) {
        for room in 6...name.count + 1 {
            let text = shortened(name, to: room)
            #expect(text.count <= room)
            if name.count <= room { #expect(text == name) }
            #expect(text.hasSuffix(FileNameParts.fileExtension(of: name)))
        }
    }
}

@Suite("Folder notes")
struct FolderNoteTests {
    private func file(_ name: String, size: UInt64? = 1) -> FolderEntry {
        FolderEntry(name: name, path: name, isFolder: false, sizeBytes: size)
    }

    @Test func onlyAKnownSizeOfZeroIsEmpty() {
        #expect(file("a.mkv", size: 0).isEmptyFile)
        #expect(!file("a.mkv", size: nil).isEmptyFile)
        #expect(!file("a.mkv", size: 5).isEmptyFile)
        #expect(!FolderEntry(name: "a", path: "a", isFolder: true, sizeBytes: 0).isEmptyFile)
    }

    @Test func aLongFolderGetsTallerRowsWhenAnyNameNeedsThem() {
        let short = [file("VID_0001.mp4"), file("VID_0002.mp4")]
        #expect(!SourceRules.needsTwoLines(short, width: 240, fontSize: 15))
        let long = short + [file("Letters.From.The.Crater.2026.2160p.WEB-DL.mkv")]
        #expect(SourceRules.needsTwoLines(long, width: 240, fontSize: 15))
        #expect(!SourceRules.needsTwoLines(long, width: 600, fontSize: 15))
        // Not laid out yet.
        #expect(!SourceRules.needsTwoLines(long, width: 0, fontSize: 15))
    }

    @Test func theHiddenFilesLineNeedsAFullyReadListWithSomethingInIt() {
        #expect(SourceRules.hiddenHint(complete: true, hidden: 3, showAll: false, entries: 2) == 3)
        #expect(SourceRules.hiddenHint(complete: false, hidden: 3, showAll: false, entries: 2) == nil)
        #expect(SourceRules.hiddenHint(complete: true, hidden: 3, showAll: true, entries: 2) == nil)
        #expect(SourceRules.hiddenHint(complete: true, hidden: 0, showAll: false, entries: 2) == nil)
        // An empty list says so itself.
        #expect(SourceRules.hiddenHint(complete: true, hidden: 3, showAll: false, entries: 0) == nil)
    }

    @Test func theSearchHintAppearsOnlyWhenSomeSourceIsNotWhole() {
        let whole = [LibraryFolderRule(path: "", included: true, kind: .auto)]
        let part = [LibraryFolderRule(path: "Films", included: true, kind: .auto)]
        #expect(LibraryRules.partial([(1, whole)]) == nil)
        #expect(LibraryRules.partial([(1, whole), (2, part)]) == PartialLibrary(folders: 2, source: 2))
        #expect(LibraryRules.partial([(1, [])]) == nil)
        let holed = whole + [LibraryFolderRule(path: "Films", included: false, kind: .auto)]
        #expect(LibraryRules.partial([(1, holed)]) == PartialLibrary(folders: 1, source: 1))
    }
}
