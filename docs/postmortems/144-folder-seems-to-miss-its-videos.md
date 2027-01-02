# A folder seemed to have lost its videos; the server did not have them

- Pull requests: #144
- Files: `apps/apple/Velox/Features/Sources/FolderPageView.swift`, `crates/velox-sources/src/cache.rs`, `crates/velox-sources/src/browse.rs`

## Symptom

The report was "some videos in some folders are not recognized". In file browsing, a folder that should hold a film showed only a `CDs` subfolder, with no error and no note.

## Root cause

The files were not on the server. The folder listing cached on the phone matched what the operating system's built-in SMB client showed for the same folder: a `CDs` folder and a subtitle file of 0 bytes, and only 0-byte files further down. The folder was last modified years ago, so it looks like a copy that never finished. The app showed what the server returned.

The app also said nothing that would point there. It reports "N other files are not shown" only when the list is otherwise empty, so a single subfolder suppresses the note. An empty video has no mark of its own either; only its size shows it. Missing files on the server therefore looked like a fault in the app.

## Dead ends

1. It was first treated as a library problem, by checking which folders had been added to the library. The report was about browsing.
2. The example given in the report was taken to be the broken folder. That folder was fine on the server and had never been opened on the phone. The phone's own folder cache recorded which folder had been opened and what was read.
3. The code was searched for a cause (hidden attribute, links, special characters, extensions) before the two listings were compared. This did find a real gap, fixed in #144: a folder the server marked hidden did not appear even with "show all". It was not the cause of this report.

## What we do now

Compare first, read code second.

1. Read the device's folder cache: which folder was read last, and what came back. `crates/velox-sources/src/cache.rs` keeps one JSON file per folder, with its path (`p`), when it was read (`r`) and its entries (`e`).
2. Look at the same folder with another client. If the two agree, the cause is on the server side. Only a difference points at the app.
3. Ask where the files were seen, and with which account: a server may hide files from some accounts.

## What guards it

Nothing can stop a server from lacking files. The app now says so where it can:

- A video of 0 bytes reads "empty file", is dimmed and does not open the player.
- A list that leaves files out ends with "N other files are not shown", also when it has subfolders.

`apps/apple/VeloxTests/FileNameTests.swift` ("Folder notes") checks when each applies, and `apps/apple/VeloxUITests/SourcesUITests.swift::testEmptyFileAndHiddenFilesOfALongFolder` checks both in a long list.

These rule out two causes in the app:

- `crates/velox-smb/tests/integration/backend.rs::release_folder_with_brackets_and_ampersand_lists_its_videos` (real Samba server, `smb.yml`): a folder whose name has brackets, `&` and non-Latin characters lists its videos and reads them. It records behaviour that already worked, so there is no fix to remove.
- `crates/velox-sources/src/browse.rs::a_folder_the_server_marks_hidden_shows_only_with_show_all` (`ci.yml`): the gap fixed in #144. Not run with the fix removed.

## Not covered

- From the client, a file the server hides from an account cannot be told apart from a file that does not exist.
- Whether this account saw fewer files than another was not recorded.

## Lesson

Compare the two listings before reading code. The example in a report may be the wrong one: first see what the device actually opened.
