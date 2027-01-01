# Velox Player 支持

[English](SUPPORT.md)

使用 Velox Player（下面简称 Velox）遇到问题，请到 [GitHub Issues](https://github.com/velox-media-studio/velox-app/issues) 提问题。写上设备和系统版本、
Velox 版本号（设置里能看到）、你做了什么、出了什么情况。Issues 是公开的，别写密码、地址和个人信息。

## 连不上 NAS

- 设备和 NAS 要在同一个网络里。
- 确认 NAS 上开了 SMB 或 WebDAV。
- 没有自动找到就手动填地址，比如 SMB 填 `192.168.1.20`，WebDAV 填 `https://nas.example/dav`。
- 检查用户名和密码，以及这个用户有没有读那个文件夹的权限。

## 本地网络权限

没开这个权限，Velox 找不到也连不上家里的设备。到系统设置里找到 Velox，打开“本地网络”。

## 字幕乱码

把字幕文件另存为 UTF-8，在字幕面板里重新添加。还不对就提 Issue。

## 文件放不了

先确认同一个文件在别处能放，排除文件不完整。然后提 Issue，写上格式信息（封装、视频和音频编码、分辨率）。
不用写文件名和片名。
