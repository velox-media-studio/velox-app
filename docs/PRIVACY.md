# Velox Player privacy policy

Effective 2027-01-01. [中文](PRIVACY.zh-CN.md)

Velox Player (called Velox below) does not collect your data. We run no servers, and the app has no
accounts, analytics, ads or tracking.

## What stays on your device

Your source addresses and user names, your library, watch history and settings,
and cached pictures. Passwords, and the sign-in token a media server returns, are kept in the system
keychain. Your own device backups may include this data, depending on your settings.

## What leaves your device

Velox connects only to the sources you add. It does not send titles, file names
or any other information to any other server, and it looks nothing up online:
posters and summaries come only from files kept next to your videos, or from a
media server you add. Web addresses written inside those files are not opened.

- **Your own servers.** Velox connects to the SMB, WebDAV, Jellyfin and Emby
  servers you add, and sends them your user name and password to sign in. It looks
  for SMB and WebDAV servers, and only those, on your local network. If a server
  redirects a request, Velox may follow it to another host. An address starting
  with `http://` is not encrypted.
- **Jellyfin and Emby.** Velox tells the server what you are playing, where you
  are and what you have watched (including what you mark yourself), and reads the
  same information from it. When signing in and talking to the server, it also
  sends the app's name and version, a generic device name (“iPhone”, “iPad” or
  “Mac”, never the name you gave your device), and an identifier derived from a
  random number, different for each server and account, which the server uses to
  tell your devices apart.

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

- Removing a source deletes its saved password and sign-in token and takes its
  titles out of your library. For a Jellyfin or Emby server, Velox also asks the
  server to sign out, if it can be reached. What the server has recorded stays on
  the server. Its address and user name, its file list and matches, your watch
  history and track choices stay on your device, so adding the same address again
  brings them back. Deleting the app removes them.
- Settings can clear the cached images and preview pictures.
- Deleting the app removes its data. The system may keep keychain passwords and
  sign-in tokens, so remove your sources first to delete them.

Velox never deletes, renames or moves your files.

## Changes and contact

Changes to this policy are published in this file. Questions:
[GitHub Issues](https://github.com/velox-media-studio/velox-app/issues). Issues are
public, so leave out personal information.
