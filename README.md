<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Phoenix Live icon">
</p>

<h1 align="center">Phoenix Live</h1>

<p align="center">
  <b>Go live everywhere at once. Native on Windows &amp; macOS, built in Rust.</b><br>
  A fast, lightweight alternative to OBS for multistreaming and recording.
</p>

<p align="center">
  <a href="https://github.com/mohamedelbanna576/phoenix-live/releases/latest"><b>Download Phoenix Live</b></a>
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
- **Sources**: screen, window, camera, mic, system audio, images, video, text, countdowns, web pages and on-screen chat.
- **Native Windows & macOS builds**:
  - **Windows (`phoenix-live.exe`)**: DirectX-accelerated GPUI interface, native screen/window/camera/WASAPI audio capture, H.264/AAC encoding via Windows Media Foundation, pure-Rust RTMP(S) multistreaming and crash-safe MP4/FLV recording.
  - **macOS (`Phoenix Live.app`)**: Zero-copy Metal compositing, VideoToolbox hardware encoding, ScreenCaptureKit, AVFoundation and Neural Engine camera background removal.
- **Recording** to MP4 straight from the stream, no second encode. The file stays playable even if your machine loses power.
- **Built for long streams**: adaptive bitrate when your upload struggles, and cameras, mics and captures that recover by themselves.
- **In English and Spanish**.

## Download & Install

### Windows

1. Download `PhoenixLive-…-windows-x64.zip` (or `phoenix-live.exe`) from [Releases](https://github.com/mohamedelbanna576/phoenix-live/releases/latest).
2. Extract and run **phoenix-live.exe**.
3. Open **Settings → Stream** (`Ctrl+,`), add your stream keys and hold **Start Streaming**.

Requires Windows 10 or Windows 11 (64-bit).

### macOS

1. Download the latest `PhoenixLive-…-macos-arm64.zip` from [Releases](https://github.com/mohamedelbanna576/phoenix-live/releases/latest).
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

## Credits & Attribution

- **Based on [Midulive](https://github.com/midudev/midulive) by midudev** (Miguel Ángel Durán).
- Thanks to [OBS Studio](https://obsproject.com) and everyone who has built it over the years for making live streaming free and open for everyone.

## License

Phoenix Live is free software under the [GNU GPL v3](LICENSE), preserving the [additional terms](NOTICE.md) from Midulive:

- **Credit**: preserves *"Based on Midulive by midudev (https://github.com/midudev/midulive)"* in the About window and legal notices.
- **Name and icon**: uses the Phoenix Live name and its own pixel-art phoenix icon. See [TRADEMARKS.md](TRADEMARKS.md).

Third-party notices are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Platform logos are trademarks of their owners.
