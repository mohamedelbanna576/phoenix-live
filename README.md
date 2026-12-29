<p align="center">
  <img src="docs/phoenix-live.svg" width="100%" alt="Phoenix Live — One studio for every destination">
</p>

<p align="center">
  <strong>Stream a widescreen show and a vertical feed from the same scene.</strong><br>
  A native Rust studio for Windows and macOS with local recording and independent RTMP destinations.
</p>

<p align="center">
  <a href="https://mohamedelbanna576.github.io/phoenix-live/"><strong>Website</strong></a>
  &nbsp; · &nbsp; <a href="https://github.com/mohamedelbanna576/phoenix-live/releases/latest"><strong>Download Phoenix Live</strong></a>
  &nbsp; · &nbsp; <a href="docs/GUIDE.md">User guide</a>
  &nbsp; · &nbsp; <a href="docs/DEVELOPMENT.md">Developer guide</a>
  &nbsp; · &nbsp; <a href="https://github.com/mohamedelbanna576/phoenix-live/issues/new/choose">Report a bug</a>
</p>

![Phoenix Live studio showing landscape and portrait previews, scene layers and the audio mixer](docs/screenshot.png)

## Get Phoenix Live

| Platform | Download 0.5.2 | Open the app |
| --- | --- | --- |
| **Windows 10 / 11** · x64 | [Windows ZIP](https://github.com/mohamedelbanna576/phoenix-live/releases/download/v0.5.2/PhoenixLive-0.5.2-windows-x64.zip) | Extract and launch `PhoenixLive.exe`. |
| **macOS 14+** · Apple Silicon | [macOS ZIP](https://github.com/mohamedelbanna576/phoenix-live/releases/download/v0.5.2/PhoenixLive-0.5.2-macos-arm64.zip) | Extract and move `Phoenix Live.app` to Applications. |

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
| Composition | D3D11 with CPU fallback | Metal on shared GPU surfaces |
| Encoding | H.264 and hardware-dependent HEVC recording | H.264 and HEVC via VideoToolbox |
| Web overlays | WebView2 visual overlays | Native browser source |
| Camera background removal | Unavailable | Supported |

The app supports English and Spanish. Twitch and YouTube sign-in require [platform credentials](docs/DEVELOPMENT.md#platform-credentials). You can stream with a key without configuring OAuth.

</details>

### New in 0.5.0 on Windows

[D3D11 encoding and Windows Graphics Capture](docs/WINDOWS-STUDIO.md) are enabled by default on supported Windows systems. Source properties include GPU color controls, transforms and keying. Swipe, slide and luma wipe also work with CPU composition.

| Feature | How to try it |
| --- | --- |
| Windowed games | Select the game window and choose whether to capture its cursor. |
| Fullscreen games | Choose **Fullscreen game (monitor)** and return to the game. This captures the focused game’s monitor, including visible overlays. [Test and limits](docs/WINDOWS-STUDIO.md#fullscreen-games) |
| Browser overlays | Add a trusted URL or HTML file and custom CSS. WebView2 renders the overlay with audio muted. |
| Application audio | Choose one process under **Settings → Audio → Application**. Adjust the microphone gate, expander and EQ independently. |
| Instant replay | Press **Ctrl+Shift+B** to buffer and **Ctrl+Shift+P** to save an MP4 while the app has focus. |

[Setup and shortcuts](docs/GUIDE.md) · [Test coverage](docs/DEVELOPMENT_STATUS.md) · [Feature matrix](docs/FEATURE_MATRIX.md)

## Performance on Windows

### Windows background CPU · development build `8623f7e`

With a looping video minimized and no output running, average total CPU moved from **1.06% to 0.01%** across two 12-second samples per build. Streaming and recording keep the engine active.

Separate exclusive fullscreen spot check at 1080p60, one 30-second run per app.

| Metric | Previous build | Current build | OBS 33.0.3 |
| --- | ---: | ---: | ---: |
| Total CPU | 0.39% | 0.46% | 0.83% |
| Scene FPS | 1022.4 | 1015.79 | 1176.67 |
| Stream frames | 1800 | 1800 | 1800 |
| Longest gap | 17 ms | 17 ms | 17 ms |

[Raw results](docs/cpu-8623f7e.json) · [Reproduction steps](docs/PERFORMANCE.md#minimized-video-playback)

### Windows CPU follow-up · development build `033ea2c`

Three 30-second exclusive fullscreen runs per build, recorded at 1080p60 on the same laptop. The capture thread used 36% fewer cycles per second. Total CPU varied across runs and showed no consistent reduction.

| Median | 0.5.1 | Development |
| --- | ---: | ---: |
| Capture thread · million cycles/s | 44.4 | 28.6 |
| Total CPU | 0.52% | 0.54% |
| Total CPU range | 0.46–0.86% | 0.40–0.58% |
| Scene FPS | 1019.88 | 1017.52 |
| Received video frames | 1800 | 1800 |

[CPU measurements](docs/cpu-033ea2c.json) · [Method and limitations](docs/PERFORMANCE.md#development-cpu-test)

### Exclusive fullscreen · 0.5.1

| Median | No capture | Phoenix Live 0.5.1 | OBS 33.0.3 |
| --- | ---: | ---: | ---: |
| Total CPU | — | 0.84% | 0.44% |
| Private memory | — | 247.4 MiB | 378.8 MiB |
| GPU engine time | — | 93.3 ms/s | 176.7 ms/s |
| Scene FPS | 1189.03 | 993.79 | 1168.64 |
| 1% low | 844.68 | 743.6 | 830.89 |
| Stream frames in 30 s | — | 1800 | 1800 |

The race fixture requested DXGI exclusive fullscreen and checked the swap chain and focus on every frame. Both apps streamed 1080p60 over local RTMP. Each setup ran three times for 30 seconds after a 12-second warm-up. Scene FPS measures uncapped Present calls in a synthetic workload. Results for commercial games can differ. Phoenix delivered 1,797, 1,800 and 1,801 video packets in the three windows, with a maximum gap of 50 ms. OBS delivered 1,800 in each with a maximum gap of 17 ms. OBS used less CPU and sustained higher scene FPS. Phoenix used less private memory and GPU engine time.

[Fullscreen measurements](docs/fullscreen-v0.5.1.json) · [How to reproduce](docs/PERFORMANCE.md)

### File playback · earlier development build

[Phoenix Live development build aa14c87](https://github.com/mohamedelbanna576/phoenix-live/commit/aa14c870e2a63fc40fdf54232dc776de0c12e4e9) and OBS Studio 33.0.3 streamed the same video, logo and stereo audio at 1080p60. Each delivered 3,600 frames in each measured minute. These are medians from three runs per app with full previews and hardware decoding enabled.

| Metric | Phoenix Live development | OBS Studio 33.0.3 |
| --- | ---: | ---: |
| CPU across 20 logical processors | 1.69% | 1.58% |
| CPU relative to one logical processor | 33.8% | 31.6% |
| Resident memory | 182.9 MiB | 524.7 MiB |
| Private memory | 302.0 MiB | 724.1 MiB |
| GPU engine time | 386.4 ms/s | 635.5 ms/s |
| Threads | 70.4 | 53.7 |
| Sampled SSIM | 0.98573 | 0.98532 |
| Sampled PSNR | 38.03 dB | 38.11 dB |

OBS used 0.11 percentage points less CPU. Phoenix used less memory and GPU engine time on this laptop. File decoding and encoder presets affect these results.

[Method and two-hour stability test](docs/PERFORMANCE.md) · [Raw measurements](docs/benchmark-windows-aa14c87.json) · [Two-hour log summary](docs/soak-aa14c87.json)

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
