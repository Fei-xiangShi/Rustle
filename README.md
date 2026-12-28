<p align="center">
  <img src="assets/icons/icon_256.png" width="88" alt="Rustle">
</p>
<h1 align="center">Rustle</h1>
<p align="center">
  <strong>Hear every note. Follow every word.</strong><br>
  A native Rust player for your local library and NetEase Cloud Music.
</p>
<p align="center">
  <a href="https://github.com/Fei-xiangShi/Rustle/releases"><img src="https://img.shields.io/github/v/release/Fei-xiangShi/Rustle?style=flat-square&color=168891" alt="Release"></a>
  <a href="https://github.com/Fei-xiangShi/Rustle/actions/workflows/rust-ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Fei-xiangShi/Rustle/rust-ci.yml?style=flat-square&label=CI" alt="Rust CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-58657a?style=flat-square" alt="AGPL-3.0-or-later"></a>
</p>
<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a>
</p>
<p align="center">
  <a href="https://github.com/Fei-xiangShi/Rustle/releases/latest"><strong>Download Rustle</strong></a> · <a href="#install">Install</a> · <a href="#shortcuts">Shortcuts</a>
</p>

[![Album art and synchronized lyrics in Rustle](assets/readme/lyrics_page.webp)](assets/screenshots/lyrics_page.png)

## Native performance

| Metric     |            Rustle | Electron players |
| :--------- | ----------------: | ---------------: |
| Startup    |   **10 ms** |           2–5 s |
| Memory     | **~250 MB** |          500 MB+ |
| Disk space |  **~15 MB** |          150 MB+ |
| CPU        |   **<0.5%** |            3–5% |

<p align="center">
  <a href="assets/screenshots/playlist.png"><img src="assets/readme/playlist.webp" width="49%" alt="Playlist"></a>
  <a href="assets/screenshots/discover.png"><img src="assets/readme/discover.webp" width="49%" alt="NetEase Cloud Music playlists"></a>
</p>

Rustle follows your system theme by default. You can also choose Light or Dark in Settings. Control playback with media keys, the Windows system tray, the macOS menu bar and Control Center, or Linux’s tray and MPRIS2 controls.

## Install

Download the package for your system from [Releases](https://github.com/Fei-xiangShi/Rustle/releases/latest).

| Platform | Architecture           | Package              |
| :------- | :--------------------- | :------------------- |
| Windows  | x86_64                 | `.msi` · `.exe` |
| macOS    | Intel · Apple Silicon | `.dmg`             |
| Linux    | x86_64                 | `.AppImage`        |

**Windows · WinGet**

```powershell
winget install FeiXiangShi.Rustle
```

**Arch Linux · AUR**

```bash
yay -S rustle-bin
```

<details>
<summary>Build from the AUR instead</summary>

```Shell
yay -S rustle
```

</details>

Rustle checks silently once per local calendar day after launch. Disable automatic checks in Settings → System. A dot on Settings indicates a new version. In Settings → About, choose **Download and update** to verify and apply it for the next launch without interrupting playback. MSI upgrades start on full exit (not when hiding to the tray) and may need administrator approval. Update source builds and managed packages such as AUR via their original channels.

The website counts requests by trigger, OS, build architecture, and app version without including IP addresses, device IDs, or listening history in these metrics. Maintainers: see [release signing](crates/rustle-updater/README.md).

## Local files and lyrics

Drag audio files into Rustle, open them from your file manager, or pass their paths on the command line. **Opening files adds them to your library and replaces the current queue.**

| Support                  | Formats                                                 |
| :----------------------- | :------------------------------------------------------ |
| Built-in audio           | MP3, FLAC, AAC, M4A (AAC / ALAC), Ogg Vorbis, WAV, AIFF |
| Optional FFmpeg fallback | Ogg, Opus, WMA                                          |
| Lyrics                   | LRC, YRC, QRC, TTML, ESLrc, LYS                         |

<details>
<summary>Configure FFmpeg for local files</summary>

If built-in decoding fails for local Ogg, Opus or WMA files, Rustle looks for `ffmpeg` on `PATH`. Set `RUSTLE_FFMPEG` to a trusted executable’s absolute path or `0` to disable it. Rustle does not download FFmpeg, require `ffprobe`, use it for streams, or register `.opus` and `.wma` file associations.

</details>

## Shortcuts

| Key                                             | Action              | Key                            | Action      |
| :---------------------------------------------- | :------------------ | :----------------------------- | :---------- |
| <kbd>Space</kbd>                                | Play / pause        | <kbd>Ctrl</kbd> + <kbd>H</kbd> | Home        |
| <kbd>Ctrl</kbd> + <kbd>N</kbd> / <kbd>P</kbd>   | Next / previous     | <kbd>Ctrl</kbd> + <kbd>K</kbd> | Search      |
| <kbd>Ctrl</kbd> + <kbd>→</kbd> / <kbd>←</kbd> | Seek forward / back | <kbd>Q</kbd>                   | Queue       |
| <kbd>Ctrl</kbd> + <kbd>↑</kbd> / <kbd>↓</kbd> | Volume up / down    | <kbd>F11</kbd>                 | Full screen |

## Development

[Report a bug or suggest a feature](https://github.com/Fei-xiangShi/Rustle/issues)

[iced](https://github.com/iced-rs/iced) · [rodio](https://github.com/RustAudio/rodio) · [symphonia](https://github.com/pdeljanov/Symphonia) · [wgpu](https://github.com/gfx-rs/wgpu) · [SQLx](https://github.com/launchbadge/sqlx) · [cosmic-text](https://github.com/pop-os/cosmic-text)

Thanks to [AMLL](https://github.com/Steve-xmh/applemusic-like-lyrics) for the lyrics format reference and [ncm-api-rs](https://github.com/SPlayer-Dev/ncm-api-rs) for the NetEase Cloud Music SDK.

[AGPL-3.0-or-later](LICENSE)
