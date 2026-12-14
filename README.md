<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Phoenix Live icon">
</p>

<h1 align="center">Phoenix Live</h1>

<p align="center">
  <b>Go live everywhere at once. Native on Windows &amp; macOS, built in Rust.</b><br>
  A fast, lightweight alternative to OBS for multistreaming and recording.
</p>

<p align="center">
  <a href="https://github.com/mohamedelbanna576/phoenix-live/releases"><b>Download Phoenix Live</b></a>
  &nbsp;·&nbsp;
  <a href="docs/GUIDE.md">Guide</a>
  &nbsp;·&nbsp;
  <a href="docs/DEVELOPMENT.md">Build from source</a>
</p>

<p align="center">
  <img src="docs/screenshot.png" alt="Phoenix Live with a horizontal and a vertical canvas, streaming to YouTube, Twitch, Kick and TikTok">
</p>

## Features

- **Multistream** to YouTube, Twitch, Kick, Instagram, TikTok, X, Facebook or any RTMP/RTMPS server. Encoded once, sent everywhere; a dropped destination reconnects on its own.
- **Horizontal and vertical at the same time**: a second 9:16 canvas with its own layout for TikTok, Instagram and YouTube Shorts.
- **Twitch and YouTube built in**: sign in and the stream key sets itself. Both chats in one panel, stream title and category without leaving the app, Twitch Enhanced Broadcasting.
- **Sources**: screen, window, camera, mic, system audio, images, video, text, countdowns, web pages (macOS) and on-screen chat.
- **Native Windows & macOS builds**:
  - **Windows (`PhoenixLive.exe`)**: DirectX-accelerated GPUI interface, native screen/window/camera/WASAPI audio capture, H.264/AAC encoding via Windows Media Foundation, pure-Rust RTMP(S) multistreaming and crash-safe MP4/FLV recording.
  - **macOS (`Phoenix Live.app`)**: Zero-copy Metal compositing, VideoToolbox hardware encoding, ScreenCaptureKit, AVFoundation and Neural Engine camera background removal.
- **Recording** to MP4 with a dedicated encoder or **Same as stream** to reuse the stream encoder. The file stays playable even if your machine loses power.
- **Built for long streams**: adaptive bitrate when your upload struggles, and cameras, mics and captures that recover by themselves.
- **In English and Spanish**.

## Light by design

Phoenix Live vs OBS Studio, streaming the exact same scene (1080p display capture, microphone, image overlay and text overlay):

| | Phoenix Live | OBS Studio 33.0.3 | Phoenix Live uses |
| --- | --- | --- | --- |
| Memory (RSS) | **178 MB** | 464 MB | **62 % less** |
| Private memory | **263 MB** | 537 MB | **51 % less** |
| GPU time | **208 ms/s** | 345 ms/s | **40 % less** |
| App size | **32 MB** | 615 MB | **95 % less** |
| CPU (one core) | **36 %** | 13 % | 23 pts more |
| Threads | **65** | 52 | 13 more |

<sub>Windows 11 26H2 · Intel Core i7-13700H (14C/20T) · NVIDIA GeForce RTX 4060 Laptop GPU · 16 GB RAM. H.264 1080p30 at 6000 kbps CBR (NVIDIA NVENC hardware encoder via Media Foundation in Phoenix Live, <code>obs_nvenc_h264_tex</code> in OBS Studio 33.0.3), AAC 160 kbps 48 kHz, streaming to a local RTMP server; 10 s warm-up + 60 s average (both apps delivered 2,129 frames). GPU time measured via Windows WDDM <code>\GPU Engine(*)\Utilization Percentage</code> across all engines. Reproducible with <a href="scripts/benchmark-windows.py"><code>scripts/benchmark-windows.py</code></a>.</sub>

On Windows, Phoenix Live ships as a single 32 MB native Rust executable using DXGI Desktop Duplication, Media Foundation hardware H.264 (NVENC / Quick Sync / AMF), WASAPI audio, and DirectX-accelerated GPUI — no Electron, no Chromium, no FFmpeg runtime. When nothing on screen changes, capture, compositing, preview, and NV12 conversion short-circuit without redrawing. *(Current Windows CPU is higher than OBS because overlays are composited in RAM before NVENC; full D3D11 VRAM compositing is planned to match macOS's zero-copy Metal + VideoToolbox pipeline.)*

## Download & Install

If no release is listed, [build from source](#build-from-source). Private repositories require GitHub access to view releases.

### Windows

1. Download `PhoenixLive-…-windows-x64.zip` (or `PhoenixLive.exe`) from [Releases](https://github.com/mohamedelbanna576/phoenix-live/releases).
2. Extract and run **PhoenixLive.exe**.
3. Open **Settings → Stream** (`Ctrl+,`), add your stream keys and hold **Start Streaming**.

Requires Windows 10 or Windows 11 (64-bit).

### macOS

1. Download the latest `PhoenixLive-…-macos-arm64.zip` from [Releases](https://github.com/mohamedelbanna576/phoenix-live/releases).
2. Unzip it and move **Phoenix Live** to Applications.
3. Open it, add your stream keys in **Settings → Stream** (`⌘,`) and hold **Start Streaming**.

Requires macOS 14 or later on Apple Silicon.

## Build from source

```sh
git clone https://github.com/mohamedelbanna576/phoenix-live && cd phoenix-live
cargo build --release
```

On Windows, the compiled executable is at `target\release\phoenix-live.exe` (with the embedded Phoenix Live icon). You can also run:

```powershell
.\scripts\package-windows.ps1
```

Signing in to Twitch or YouTube needs your own app credentials in `.env.local`: see [Development](docs/DEVELOPMENT.md#platform-credentials).

## License

Phoenix Live is free software under the [GNU GPL v3](LICENSE). See [NOTICE.md](NOTICE.md) and [TRADEMARKS.md](TRADEMARKS.md) for license and trademark terms.

Third-party notices are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Platform logos are trademarks of their owners.
