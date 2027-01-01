# Velox Player support

[中文](SUPPORT.zh-CN.md)

For help with Velox Player (called Velox below), open an issue at
[GitHub Issues](https://github.com/velox-media-studio/velox-app/issues). Say which
device and system version you use, the Velox version (in Settings), what you did
and what happened. Issues are public: leave out passwords, addresses and other
personal information.

## I can't connect to my NAS

- Put the device and the NAS on the same network.
- Check that SMB or WebDAV is turned on at the NAS.
- If it is not found automatically, type its address, for example `192.168.1.20`
  for SMB or `https://nas.example/dav` for WebDAV.
- Check the user name and password, and that this user may read the folder.

## Local network permission

Without it Velox cannot find or reach devices at home. Open the system Settings,
find Velox, and turn on Local Network.

## Subtitles show as garbled text

Save the subtitle file as UTF-8 and add it again from the subtitle panel. If it is
still wrong, open an issue.

## A file won't play

Check that the same file plays elsewhere, so you know it is complete. Then open an
issue with the format details (container, video and audio codec, resolution). No
file names or titles are needed.
