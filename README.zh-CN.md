<p align="center">
  <img src="assets/icons/icon_256.png" width="88" alt="Rustle">
</p>
<h1 align="center">Rustle</h1>
<p align="center">
  <strong>听见每个音符，跟上每一句歌词。</strong><br>
  用 Rust 打造的原生桌面播放器，收藏在本地和网易云音乐里的歌，都能在这里听。
</p>
<p align="center">
  <a href="https://github.com/Fei-xiangShi/Rustle/releases"><img src="https://img.shields.io/github/v/release/Fei-xiangShi/Rustle?style=flat-square&color=168891" alt="Release"></a>
  <a href="https://github.com/Fei-xiangShi/Rustle/actions/workflows/rust-ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Fei-xiangShi/Rustle/rust-ci.yml?style=flat-square&label=CI" alt="Rust CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-58657a?style=flat-square" alt="AGPL-3.0-or-later"></a>
</p>
<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b>
</p>
<p align="center">
  <a href="https://github.com/Fei-xiangShi/Rustle/releases/latest"><strong>下载 Rustle</strong></a> · <a href="#安装">安装</a> · <a href="#快捷键">快捷键</a>
</p>

[![Rustle 沉浸式歌词与专辑封面](assets/readme/lyrics_page.webp)](assets/screenshots/lyrics_page.png)

## 原生性能

| 指标     |              Rustle | Electron 播放器 |
| :------- | ------------------: | --------------: |
| 启动时间 |     **10 ms** |         2–5 秒 |
| 内存占用 | **约 250 MB** |         500 MB+ |
| 磁盘占用 |  **约 15 MB** |         150 MB+ |
| CPU 占用 |     **<0.5%** |           3–5% |

<p align="center">
  <a href="assets/screenshots/playlist.png"><img src="assets/readme/playlist.webp" width="49%" alt="Playlist"></a>
  <a href="assets/screenshots/discover.png"><img src="assets/readme/discover.webp" width="49%" alt="NetEase Cloud Music playlists"></a>
</p>

主题默认跟随系统，也可以在设置中固定为浅色或深色。支持全局媒体键。你也可以从 Windows 系统托盘、macOS 菜单栏与控制中心，或 Linux 托盘与 MPRIS2 媒体控件操作播放。

## 安装

从 [Releases](https://github.com/Fei-xiangShi/Rustle/releases/latest) 下载适合你系统的安装包。

| 平台    | 架构                   | 安装包               |
| :------ | :--------------------- | :------------------- |
| Windows | x86_64                 | `.msi` · `.exe` |
| macOS   | Intel · Apple Silicon | `.dmg`             |
| Linux   | x86_64                 | `.AppImage`        |

**Windows · WinGet**

```powershell
winget install FeiXiangShi.Rustle
```

**Arch Linux · AUR**

```bash
yay -S rustle-bin
```

<details>
<summary>通过 AUR 从源码安装</summary>

```Shell
yay -S rustle
```

</details>

Rustle 启动后每天静默检查一次更新，可在「设置 → 系统」关闭。发现新版本时，设置入口会出现小圆点。在「设置 → 关于」手动检查或选择「下载并更新」，验证通过后自动安装，下次启动生效，不会中断播放。MSI 版在真正退出时启动系统安装程序，可能需要管理员授权；收起到托盘不算退出。源码和 AUR 等托管安装请通过原渠道更新。

官网按检查方式、系统、客户端架构和版本统计请求量，不在统计数据中写入 IP、设备标识或播放记录。维护者请参阅[发布签名配置](crates/rustle-updater/README.md)。

## 本地文件与歌词

可以拖入音频文件、使用系统「打开方式」，或从命令行传入文件路径。打开文件会将歌曲加入本地曲库，并替换当前播放队列。

| 支持方式         | 格式                                                     |
| :--------------- | :------------------------------------------------------- |
| 内置解码         | MP3、FLAC、AAC、M4A（AAC / ALAC）、Ogg Vorbis、WAV、AIFF |
| 可选 FFmpeg 解码 | Ogg、Opus、WMA                                           |
| 歌词             | LRC、YRC、QRC、TTML、ESLrc、LYS                          |

<details>
<summary>为本地文件配置 FFmpeg</summary>

本地 Ogg、Opus 或 WMA 文件无法由内置解码器打开时，Rustle 会尝试从 `PATH` 查找 `ffmpeg`，无需安装 `ffprobe`。可在启动前设置 `RUSTLE_FFMPEG` 为可信的可执行文件绝对路径，或设为 `0` 禁用。此功能不下载程序，也不处理网络流。系统文件关联不单独注册依赖 FFmpeg 的 `.opus` 和 `.wma`。

</details>

## 快捷键

| 按键                                            | 播放控制        | 按键                           | 导航 |
| :---------------------------------------------- | :-------------- | :----------------------------- | :--- |
| <kbd>Space</kbd>                                | 播放 / 暂停     | <kbd>Ctrl</kbd> + <kbd>H</kbd> | 首页 |
| <kbd>Ctrl</kbd> + <kbd>N</kbd> / <kbd>P</kbd>   | 下一首 / 上一首 | <kbd>Ctrl</kbd> + <kbd>K</kbd> | 搜索 |
| <kbd>Ctrl</kbd> + <kbd>→</kbd> / <kbd>←</kbd> | 快进 / 快退     | <kbd>Q</kbd>                   | 队列 |
| <kbd>Ctrl</kbd> + <kbd>↑</kbd> / <kbd>↓</kbd> | 调高 / 降低音量 | <kbd>F11</kbd>                 | 全屏 |

## 参与开发

[反馈问题或提出建议](https://github.com/Fei-xiangShi/Rustle/issues)

[iced](https://github.com/iced-rs/iced) · [rodio](https://github.com/RustAudio/rodio) · [symphonia](https://github.com/pdeljanov/Symphonia) · [wgpu](https://github.com/gfx-rs/wgpu) · [SQLx](https://github.com/launchbadge/sqlx) · [cosmic-text](https://github.com/pop-os/cosmic-text)

感谢 [AMLL](https://github.com/Steve-xmh/applemusic-like-lyrics) 提供歌词格式参考，以及 [ncm-api-rs](https://github.com/SPlayer-Dev/ncm-api-rs) 提供网易云音乐 SDK。

[AGPL-3.0-or-later](LICENSE)
