<p align="center">
  <img src="docs/phoenix-live.svg" width="100%" alt="Phoenix Live — One studio for every destination">
</p>

<p align="center">
  <strong>Stream a widescreen show and a vertical feed from the same scene.</strong><br>
  A native Rust studio for Windows and macOS with local recording and independent RTMP destinations.
</p>

<p align="center">
  <a href="https://github.com/mohamedelbanna576/phoenix-live/releases/latest"><strong>Download Phoenix Live</strong></a>
  &nbsp; · &nbsp; <a href="docs/GUIDE.md">User guide</a>
  &nbsp; · &nbsp; <a href="docs/DEVELOPMENT.md">Developer guide</a>
  &nbsp; · &nbsp; <a href="https://github.com/mohamedelbanna576/phoenix-live/issues/new/choose">Report a bug</a>
</p>

![Phoenix Live studio showing landscape and portrait previews, scene layers and the audio mixer](docs/screenshot.png)

## Get Phoenix Live

| Platform | Download 0.4.1 | Open the app |
| --- | --- | --- |
| **Windows 10 / 11** · x64 | [Windows ZIP](https://github.com/mohamedelbanna576/phoenix-live/releases/download/v0.4.1/PhoenixLive-0.4.1-windows-x64.zip) | Extract and launch `PhoenixLive.exe`. |
| **macOS 14+** · Apple Silicon | [macOS ZIP](https://github.com/mohamedelbanna576/phoenix-live/releases/download/v0.4.1/PhoenixLive-0.4.1-macos-arm64.zip) | Extract and move `Phoenix Live.app` to Applications. |

> [!NOTE]
> Sign in to GitHub with repository access to download [releases and SHA-256 checksums](https://github.com/mohamedelbanna576/phoenix-live/releases). Updates are manual while this repository is private. The Windows executable is unsigned. The Mac build is ad-hoc signed without Apple notarization, so Gatekeeper may block it.

## Your first stream

1. **Frame your scene.** Use **+** in Sources to add a window, camera or image. Drag the handles in the preview to resize it.
2. **Check the mix.** Record a short clip first. Use `Ctrl+Shift+R` on Windows or `⇧⌘R` on Mac to start and stop.
3. **Choose destinations.** Open **Settings → Stream**, add your stream keys and enable the channels you want. Hold **Start Streaming** to go live.

[Keyboard shortcuts](docs/GUIDE.md#shortcuts) · [Where to find stream keys](docs/GUIDE.md#destinations) · [OAuth setup for custom builds](docs/DEVELOPMENT.md#platform-credentials)

## In the studio

| | What you can do |
| --- | --- |
| **Multistream** | Send video to YouTube, Twitch, Kick, TikTok, Instagram, Facebook, X or a custom RTMP(S) server. Each destination reconnects independently. |
| **Dual layouts** | Reframe your camera and overlays for a 9:16 audience while keeping a separate 16:9 composition. |
| **Live production** | Layer capture, video, graphics, countdowns and chat. Highlight a message or switch scenes with a shortcut. |
| **Recording** | Reuse the live encoder with **Same as stream**, or choose an independent recording quality for your local copy. |
| **Audio** | Mix microphone and system audio. Monitor levels before going live. |

<details>
<summary><strong>Platform differences</strong></summary>

| Capability | Windows | macOS |
| --- | --- | --- |
| Capture | DXGI and Windows capture APIs | ScreenCaptureKit and AVFoundation |
| Composition | CPU in BGRA, DirectX interface | Metal on shared GPU surfaces |
| Encoding | H.264 via Media Foundation, hardware or software | H.264 and HEVC via VideoToolbox |
| Web overlays | Capture a browser window | Native browser source |
| Camera background removal | Unavailable | Supported |

The app supports English and Spanish. Twitch and YouTube sign-in require [platform credentials](docs/DEVELOPMENT.md#platform-credentials). You can stream with a key without configuring OAuth.

</details>

### Windows development preview

[Try D3D11 encoding and Windows Graphics Capture](docs/WINDOWS-STUDIO.md) in a build from this branch. This branch enables both paths by default on supported Windows systems. Source properties include GPU color controls, transforms and keying. Swipe, slide and luma wipe also work with CPU composition. The published v0.4.1 packages predate these changes.

| Preview feature | How to try it |
| --- | --- |
| Windowed games | Select the game window and choose whether to capture its cursor. |
| Fullscreen games | Choose **Fullscreen game (monitor)** and return to the game. This captures the focused game’s monitor, including visible overlays. [Test and limits](docs/WINDOWS-STUDIO.md#fullscreen-games) |
| Browser overlays | Add a trusted URL or HTML file and custom CSS. WebView2 renders the overlay with audio muted. |
| Application audio | Choose one process under **Settings → Audio → Application**. Adjust the microphone gate, expander and EQ independently. |
| Instant replay | Press **Ctrl+Shift+B** to buffer and **Ctrl+Shift+P** to save an MP4 while the app has focus. |

[Setup and shortcuts](docs/GUIDE.md) · [Test coverage](docs/DEVELOPMENT_STATUS.md) · [Feature matrix](docs/FEATURE_MATRIX.md)

## Performance on Windows

[Phoenix Live c883251](https://github.com/mohamedelbanna576/phoenix-live/commit/c88325158cae395571385e136746a7c3d37249a5) and OBS Studio 33.0.3 streamed the same moving video and logo to a local RTMP receiver at 1080p30. Both delivered 1,800 video frames per minute in all measured runs. These are medians from three one-minute runs per app on one laptop.

| Metric | Phoenix Live development | OBS Studio 33.0.3 |
| --- | ---: | ---: |
| CPU across 20 logical processors | 1.05% | 1.17% |
| CPU relative to one logical processor | 21.0% | 23.4% |
| Resident memory | 172.2 MiB | 367.6 MiB |
| Private memory | 298.1 MiB | 417.6 MiB |
| GPU engine time | 291.0 ms/s | 372.3 ms/s |
| Sampled SSIM | 0.99036 | 0.98870 |
| Sampled PSNR | 39.70 dB | 39.52 dB |

Phoenix used 0.12 percentage points less total CPU and about 53% less resident memory at the median. Encoder presets differ. Picture scores cover 18 matched crops per app. Games, web overlays, replay and extra audio inputs were off.

[Method and individual runs](docs/PERFORMANCE.md) · [Measurement data](docs/benchmark-windows-c883251.json) · [Historical v0.4.1 data](docs/benchmark-windows.json)

## Build from source

Install stable Rust and the [platform prerequisites](docs/DEVELOPMENT.md). Then run

```sh
git clone https://github.com/mohamedelbanna576/phoenix-live.git
cd phoenix-live
cargo build --release --locked
```

For a distributable package, run `.\scripts\package-windows.ps1` in PowerShell or `sh ./scripts/bundle.sh --no-install` on macOS.

## Project

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Builds](https://github.com/mohamedelbanna576/phoenix-live/actions/workflows/build.yml) · [Releases](https://github.com/mohamedelbanna576/phoenix-live/releases)

Phoenix Live is distributed under [GPL v3](LICENSE). See [additional terms](NOTICE.md), [trademarks](TRADEMARKS.md) and [third-party licenses](THIRD_PARTY_LICENSES.md). Platform logos belong to their respective owners.
