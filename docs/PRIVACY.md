# Velox Player privacy policy

Effective 2027-01-01. [中文](PRIVACY.zh-CN.md)

Velox Player (called Velox below) does not collect your data. We run no servers, and the app has no
accounts, analytics, ads or tracking.

## What stays on your device

Your source addresses and user names, your library, watch history and settings,
and cached pictures. Passwords are kept in the system keychain. Your own device
backups may include this data, depending on your settings.

## What leaves your device

- **Movie information (TMDB).** To find posters and summaries, Velox sends
  [TMDB](https://www.themoviedb.org) the title and year it works out from file and
  folder names (or an ID found in them or in files next to them), your language, and the app's name and version.
  Images are downloaded from TMDB. TMDB can see your IP address, and
  [its privacy policy](https://www.themoviedb.org/privacy-policy) applies. This
  happens when your folders are scanned. A file
  whose name cannot be understood may have most of that name sent as the title.
- **Your own servers.** Velox connects to the SMB and WebDAV servers you add, and
  sends them your user name and password to sign in. It looks for such servers on
  your local network. A WebDAV address starting with `http://` is not encrypted.

Nothing is sent to us. If you have chosen in your system settings to share crash
data with app developers, Apple may give us anonymous crash reports.
<!-- iCloud sync: remove these two comment lines when it ships.

## iCloud sync

Your sources, watch progress and playback settings are stored in your own iCloud
account so your devices can share them; passwords go in iCloud Keychain. We
cannot read any of it. You can turn sync off in Velox, or delete Velox's data
from iCloud there.
-->

## Deleting your data

- Removing a source deletes its saved password and takes its titles out of your
  library. Its address and user name, its file list and matches, your watch
  history and track choices stay on your device, so adding the same address again
  brings them back. Deleting the app removes them.
- Settings can clear the cached images and preview pictures.
- Deleting the app removes its data. The system may keep keychain passwords, so
  remove your sources first to delete them.

Velox never deletes, renames or moves your files.

## Changes and contact

Changes to this policy are published in this file. Questions:
[GitHub Issues](https://github.com/velox-media-studio/velox-app/issues). Issues are
public, so leave out personal information.
