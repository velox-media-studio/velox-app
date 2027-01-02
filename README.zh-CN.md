# Velox

[![CI](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml/badge.svg)](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml)

[English](README.md)

Velox 是一个离线优先的跨平台媒体播放器：Rust 核心，各平台原生界面，libmpv
播放。

## 现在到哪一步

**还在早期开发，没有正式发布包。**

| 平台 | 状态 |
|---|---|
| iPhone、iPad、Mac | 从源码编译可用：媒体库、本地 / WebDAV / SMB / Jellyfin / Emby 来源、搜索、设置、播放器 |
| Android | 在做：主要页面都有，还不能添加 Jellyfin、Emby 服务器 |
| Apple TV、Android TV、Windows、Linux、鸿蒙 | 只有外壳 |

## 架构

```mermaid
flowchart TD
  A["iPhone, iPad, Mac (SwiftUI)<br>Android (Compose)"] --> F[velox-ffi]
  F --> C[velox-core]
  C --> S[来源与网络]
  C --> L[媒体库]
  C --> P[播放]
  P --> M["libmpv (velox-mpv-builds)"]
  M --> O[屏幕和声音]
```

[docs/architecture.html](docs/architecture.html) 讲各个模块和主要流程，可切换中英文。
GitHub 不显示 HTML 页面，下载这个文件后用浏览器打开。

**核心库里已经有，并且有测试：**

- 电影、剧集、动画的文件名识别（`velox-naming`）
- NFO 读取、TMDB 客户端、匹配与图片缓存（`velox-metadata`、`velox-library`）
- 只读文件头获取媒体信息，不解码（`velox-probe`）
- SQLite 媒体库数据库：WAL 读写/图片/搜索多连接隔离、版本化迁移、搜索、继续观看、已看标记（`velox-storage`）
- 本地文件夹、HTTP、WebDAV、SMB 2/3，以及共享的 `rustls` SHA-256 证书指纹校验底座（`velox-protocol`、`velox-smb`）
- 来源管理与文件夹浏览（`velox-sources`）
- Jellyfin 与 Emby 客户端，复用 `velox-protocol` 的 TLS 证书固定底座（`velox-mediaserver`）
- 多设备同步用的改动记录和合并（`velox-storage`，还没有 App 接上 iCloud）
- 播放会话：纯函数状态机核心、轨道与记忆、倍速、延迟、章节、外挂字幕（UTF-8/GBK/Big5）、进度条预览图与黑边裁剪（`velox-player`、`velox-session`、`velox-preview`）
- 纯 Rust 应用编排层（`velox-core`）与薄 UniFFI 绑定层（`velox-ffi`）

**还没完成：** 后台音频与锁屏控制、画中画、App 里手动改匹配、服务器转码、Plex、NFS、SFTP、App 里的 iCloud 同步，以及电视、Windows、Linux、鸿蒙的完整界面。HDR 输出和 NAS 播放还没有在真机上大范围验证。

计划见 [docs/ROADMAP.md](docs/ROADMAP.md)。

## 目录

| 路径 | 内容 |
|---|---|
| `crates/velox-model` | 共用的数据类型 |
| `crates/velox-naming` | 电影、剧集、动画文件名解析 |
| `crates/velox-player` | libmpv 参数、播放状态机、mpv 桥接接口 |
| `crates/velox-preview` | 进度条预览帧抓取、预览缓存与黑边检测 |
| `crates/velox-session` | 一次播放：加载、轨道、字幕、进度、重连 |
| `crates/velox-protocol` | 按位置读字节的来源、列目录接口、共享 TLS 证书固定、HTTP/WebDAV、预读、本机代理 |
| `crates/velox-smb` | SMB 2 和 3，基于 `smb2` crate |
| `crates/velox-mediaserver` | Jellyfin 和 Emby 客户端 |
| `crates/velox-sources` | 连接和管理来源：地址、密码、状态、按文件夹浏览 |
| `crates/velox-scan` | 列出来源里的文件，记录视频和附属文件 |
| `crates/velox-storage` | SQLite 媒体库数据库 |
| `crates/velox-metadata` | NFO、TMDB、图片、匹配 |
| `crates/velox-probe` | 从文件头读取媒体信息 |
| `crates/velox-library` | 串起扫描、文件名识别、NFO、TMDB 匹配和入库 |
| `crates/velox-core` | 纯 Rust 应用编排层（运行时、扫描调度、图片/探测队列、播放与列表解析） |
| `crates/velox-ffi` | 基于 `velox-core` 给 Swift 和 Kotlin 用的薄 UniFFI 绑定 |
| `crates/uniffi-bindgen` | 生成绑定代码的命令行工具 |
| `crates/velox-test-support` | 测试用的假文件系统、假 HTTP 和 TMDB 服务 |
| [`apps/apple/`](apps/apple/README.md) | iPhone、iPad、Mac 的 SwiftUI App，含 Apple TV 壳（[`apps/apple/TV/`](apps/apple/TV/README.md)） |
| [`apps/android/`](apps/android/README.md) | Android 手机和平板的 Jetpack Compose App（无 Gradle），含 Android TV 壳（[`apps/android/tv/`](apps/android/tv/README.md)） |
| [`apps/windows/`](apps/windows/README.md) | Windows 原生壳（WinUI 3 + D3D11 `SwapChainPanel` HDR 合成） |
| [`apps/linux/`](apps/linux/README.md) | Linux 原生壳（GTK4 + Libadwaita / `gtk4-rs` + Wayland HDR subsurface） |
| [`apps/harmonyos/`](apps/harmonyos/README.md) | 鸿蒙 HarmonyOS NEXT 原生壳（ArkUI / ArkTS + `XComponent` `OHNativeWindow` HDR） |
| [`apps/cli/`](apps/cli/README.md) | 直接链接 `velox-core`、`velox-session` 和 `libmpv` 的 Rust 命令行工具（`velox`）：文件名解析、文件头探测、来源管理、扫描、查库与播放 |
| [`design/`](design/README.md) | 跨平台设计 Token（`tokens.json`）、交互原型（`ui.html`）与主题同步脚本的单一数据源 |
| [`i18n/`](i18n/README.md) | 跨平台多语言文案的单一数据源 |

数据按这样送到播放器：

```text
HTTP、WebDAV、SMB、Jellyfin、Emby  ->  127.0.0.1 上的 HTTP 代理  ->  libmpv
本地文件或文件描述符  --------------------------------->  libmpv
```

## 构建和测试

### Rust 核心

需要较新的稳定版 Rust 工具链，带 `rustfmt` 和 `clippy`。CI 主要在 Linux ARM64
上跑 Rust 检查；Windows 上只测 `velox-player`，并检查 `velox-ffi` 能编译。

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
python3 apps/android/build.py test
python3 apps/android/build.py debug
python3 apps/android/build.py release
```

第一次构建会从 Google 和 Maven Central 的仓库下载固定版本的库，并核对
SHA-256。

`./scripts/build-android.sh` 构建 Rust 库和 Kotlin 绑定，需要 Android NDK、
`cargo-ndk` 和 Rust 目标 `aarch64-linux-android`、`armv7-linux-androideabi`、
`x86_64-linux-android`。它还会下载播放库，并编出一个 debug APK。

### Apple

需要 Xcode 27.3 或更新版本，以及 Rust 目标 `aarch64-apple-ios`、`aarch64-apple-ios-sim`、`aarch64-apple-darwin`。GitHub 不跑 Xcode 测试，也不编这个 App（只对 Apple TV 的文件做类型检查），所以改了 App，合并前在自己的 Mac 上编译和测试，只需一条命令：

```bash
./scripts/check-apple.sh all
```

第一次运行会下载 libmpv，并构建 Rust 核心和 Swift 绑定；已经完成的步骤会跳过。只跑一部分时，用 `build`、`test` 或 `ui` 代替 `all`。加 `--ios 18.5` 用 iOS 18.5，默认是 27.0。脚本自己建模拟器，结束时删掉，产物写在 `build/check-apple/`。

## 会连哪些网络

Velox 没有自建后端，没有账号，没有统计。

- 苹果 App 不联网查资料：海报和简介只用片子旁边自带的文件。打开放在 iCloud 云盘里的文件时，
  它会请系统先把文件下载下来。
- 核心库只连你给它的来源（HTTP、WebDAV、SMB、Jellyfin、Emby）。如果这些服务器把
  请求重定向，核心库可能跟到另一台主机。
- 核心库里仍有可选的 TMDB 客户端（`api.themoviedb.org`、`image.tmdb.org`），只有拿到你自己的
  TMDB 密钥时才会访问：安卓 App 可以填，苹果 App 不能。
- 播放代理只监听 `127.0.0.1`。

This product uses the TMDB API but is not endorsed or certified by TMDB.

## 相关仓库

- [velox-mpv-builds](https://github.com/velox-media-studio/velox-mpv-builds)：
  用官方 mpv 源码打补丁编译只含 LGPL 部分的 `libmpv`。里面有苹果、安卓、Linux、Windows
  的编译脚本；[`mpv.lock`](mpv.lock) 锁定的版本用于苹果和安卓。

## 许可证

[Mozilla Public License 2.0](LICENSE)。FFmpeg、mpv 和 libplacebo 按 LGPL
动态库方式使用，由 `velox-mpv-builds` 构建。
