# Velox

[![CI](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml/badge.svg)](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml)

[English](README.md)

Velox 是一个离线优先的跨平台媒体播放器：Rust 核心，各平台原生界面，libmpv
播放。

## 现在到哪一步

**还在早期开发。没有可以安装的版本。** 苹果端 App 能通过 Rust 核心和 libmpv 打开本地视频文件播放；媒体库页面还是示例数据。还没有后台播放、锁屏控制和画中画，HDR 没有验证。安卓 App 还不能放视频。没有在真实 NAS 和真实 iPhone 上测过。

**核心库里已经有，并且有测试：**

- 识别电影、剧集、动画的文件名
- NFO 读取、TMDB 客户端、图片缓存
- 只读文件头获取媒体信息，不解码
- 把文件夹扫描进 SQLite 媒体库，支持搜索、继续观看、已看标记
- 扫描入库流程：扫描来源，识别文件名、读取 NFO 和媒体信息，把电影和剧集匹配到 TMDB 条目后写入媒体库；拿不准的留给用户确认。App 界面还没接上
- 读取本地文件夹、HTTP、WebDAV、SMB 2/3（SMB 对着 Samba 测过）
- 来源管理（本地文件夹、WebDAV、SMB）：连接、保存、改密码、信任指定的服务器证书、离线状态、按文件夹浏览。密码还没有存进系统钥匙串，App 界面还没接上
- Jellyfin 和 Emby 客户端（Emby 没有连过真实服务器）
- 播放会话：轨道、跳转、倍速、延迟、章节，以及 UTF-8、GBK、Big5 等编码的外挂字幕
- 本机 HTTP 代理，带预读和断线重连

**做了一部分：**

- 电影详情和剧集页面，只有示例数据
- 苹果端播放本地文件：播放、暂停、跳转、音轨和字幕切换、出错提示（在 iOS 模拟器和 Mac 上测过，没有在真实 iPhone、iPad 上测）
- Swift 和 Kotlin 绑定：只有播放、媒体库数据库和文件名识别
- HDR、杜比视界和音频直通：能生成参数，没有在设备上验证

**还没开始：** 安卓 App 里播放视频、后台播放和锁屏控制、Plex、NFS、SFTP、局域网发现、系统钥匙串存储、画中画，以及 Windows、Linux 和电视端 App。

计划见 [docs/ROADMAP.md](docs/ROADMAP.md)。

## 目录

| 路径 | 内容 |
|---|---|
| `crates/velox-model` | 共用的数据类型 |
| `crates/velox-player` | libmpv 参数、播放状态机、mpv 桥接接口 |
| `crates/velox-session` | 一次播放：加载、轨道、字幕、进度、重连 |
| `crates/velox-protocol` | 按位置读字节的来源、列目录接口、HTTP 和 WebDAV、预读、本机代理 |
| `crates/velox-smb` | SMB 2 和 3，基于 `smb2` crate |
| `crates/velox-mediaserver` | Jellyfin 和 Emby 客户端 |
| `crates/velox-sources` | 连接和管理来源：地址、密码、状态、按文件夹浏览 |
| `crates/velox-scan` | 列出来源里的文件，记录视频和附属文件 |
| `crates/velox-storage` | SQLite 媒体库数据库 |
| `crates/velox-metadata` | 文件名识别、NFO、TMDB、图片、匹配 |
| `crates/velox-probe` | 从文件头读取媒体信息 |
| `crates/velox-library` | 串起扫描、文件名识别、NFO、TMDB 匹配和入库 |
| `crates/velox-test-support` | 测试用的假文件系统、假 HTTP 和 TMDB 服务 |
| `crates/velox-ffi` | 给 Swift 和 Kotlin 用的 UniFFI 绑定 |
| [`androidApp/`](androidApp/README.md) | Android 手机和平板的 Jetpack Compose App |
| [`iosApp/`](iosApp/README.md) | iPhone、iPad、Mac 的 SwiftUI App |

数据按这样送到播放器：

```text
HTTP、WebDAV、SMB 来源  ->  127.0.0.1 上的 HTTP 代理  ->  libmpv
本地文件或文件描述符  --------------------------------->  libmpv
```

核心库已经这样做了。苹果端 App 按这条路播放本地文件，还不能打开网络来源。

## 构建和测试

### Rust 核心

需要较新的稳定版 Rust 工具链，带 `rustfmt` 和 `clippy`。CI 在 Linux 和 Windows
上跑测试。

```bash
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check licenses      # 需要 cargo-deny
```

需要服务器的 SMB 测试在没有搭服务器时会跳过，搭法见
[`crates/velox-smb/tests/samba/setup.sh`](crates/velox-smb/tests/samba/setup.sh)。
在 macOS 上，`./scripts/test-webdav.sh` 用系统自带的 Apache 检查 WebDAV。

### Android

不用 Gradle，也不用 Android Studio。需要 JDK 21、Android SDK platform
`android-37.0`、Build-Tools 37.0.0 和 Python 3。

```bash
python3 androidApp/build.py test
python3 androidApp/build.py debug
python3 androidApp/build.py release
```

第一次构建会从 Google 和 Maven Central 的仓库下载固定版本的库，并核对
SHA-256。

`./scripts/build-android.sh` 构建 Rust 库和 Kotlin 绑定，需要 Android NDK、
`cargo-ndk` 和 Rust 目标 `aarch64-linux-android`、`armv7-linux-androideabi`、
`x86_64-linux-android`。App 现在还不加载它们。

### Apple

需要 Xcode 27.3 或更新版本。

App 链接了 Rust 核心和 libmpv，要先下载 libmpv、构建核心：

```bash
./scripts/fetch-mpv.sh apple
./scripts/build-apple.sh --slice all --profile debug
xcodebuild -project iosApp/Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'platform=macOS' -derivedDataPath iosApp/build/DerivedData \
  CODE_SIGNING_ALLOWED=NO build
```

iOS 模拟器改用 `-destination 'generic/platform=iOS Simulator'`。

需要 Rust 目标 `aarch64-apple-ios`、`aarch64-apple-ios-sim`、`aarch64-apple-darwin`。

## 会连哪些网络

Velox 没有自建后端，没有账号，没有统计。

- 现在的 App 自己不发任何网络请求。打开放在 iCloud 云盘里的文件时，苹果端会请系统先把它下载下来。
- 核心库只连你给它的来源（HTTP、WebDAV、SMB、Jellyfin、Emby）。如果这些服务器把
  请求重定向，核心库可能跟到另一台主机。
- 只有拿到你自己的 TMDB 密钥时，核心库才能访问 TMDB
  （`api.themoviedb.org`、`image.tmdb.org`）。
- 播放代理只监听 `127.0.0.1`。

This product uses the TMDB API but is not endorsed or certified by TMDB.

## 相关仓库

- [velox-mpv-builds](https://github.com/velox-media-studio/velox-mpv-builds)：
  构建只含 LGPL 部分的 `libmpv`，面向 Apple 平台和 Android。
- [mpv](https://github.com/velox-media-studio/mpv)：上面构建所用的 fork。

## 许可证

[Mozilla Public License 2.0](LICENSE)。FFmpeg、mpv 和 libplacebo 按 LGPL
动态库方式使用，由 `velox-mpv-builds` 构建。
