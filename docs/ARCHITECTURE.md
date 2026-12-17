# Phoenix Live — Architecture Overview

> This document describes the earlier 5a8dadf baseline. See the [development handoff](DEVELOPMENT_STATUS.md) for subsequent Windows changes and verification.

## Workspace Layout

```text
phoenix-live/
├── src/                        # Application crate (#![forbid(unsafe_code)])
│   ├── main.rs                 # Entry point, CLI flags (--selftest, --import-obs, --finish-update)
│   ├── config.rs               # Persistent configuration (scenes, sources, destinations, audio/video/output)
│   ├── i18n.rs                 # Localization helpers (tr!, trf!)
│   ├── logging.rs              # Lock-free bounded async file logger + panic hook
│   ├── obs_import.rs           # OBS Studio profile & scene collection importer
│   ├── selftest.rs             # Headless end-to-end verification runner
│   ├── update.rs               # GitHub Releases update discovery and verification
│   ├── engine/
│   │   ├── core.rs             # Master compositor loop, capture lifecycle, encoding pipelines, dynamic bitrate
│   │   ├── compositor.rs       # macOS Metal GPU compositor (NV12 IOSurface direct render)
│   │   ├── compositor_win.rs   # Windows compositor (migrating from CPU BGRA to native D3D11 GPU compositor)
│   │   ├── capture.rs          # CaptureKey, DisplayRef, FrameSlot, MaskedSlot
│   │   ├── devices.rs / _win   # Display, Window, Camera, Microphone, System Audio capture workers
│   │   ├── media.rs / _win     # Video file playback source
│   │   ├── browser.rs / _win   # Browser source (WKWebView on macOS, WebView2 planned on Windows)
│   │   ├── video_encoder.rs/_win # Hardware/software video encoding + KeyframeClock
│   │   ├── audio.rs            # 48 kHz stereo float mixer, drift correction, multi-rate AAC encoding
│   │   ├── voice.rs            # High-pass filter, compressor, clip detector, lookahead limiter
│   │   ├── recorder.rs         # Crash-resistant native MP4 muxer with periodic moov checkpoints
│   │   ├── flv.rs / rtmp.rs    # Native FLV/AMF0 muxer and RTMP/RTMPS client (no FFmpeg dependency)
│   │   ├── output.rs           # Multistream fan-out with per-destination bounded queues & reconnect
│   │   ├── enhanced.rs         # Twitch Enhanced Broadcasting (multitrack Enhanced RTMP)
│   │   ├── gpu.rs              # GPU telemetry and pipeline diagnostics
│   │   └── sys.rs              # Shared video frame clock grid and cross-platform buffer aliases
│   ├── twitch/                 # Twitch OAuth device flow, Helix API, IRC chat, commands
│   ├── youtube/                # YouTube OAuth PKCE, Data API v3, live chat polling
│   └── ui/                     # Native GPUI desktop interface (MainView, PreviewView, Dock, Settings, Dialogs)
├── crates/platform/            # Safe wrappers over native OS APIs (all `unsafe` FFI isolated here)
│   └── src/win/
│       ├── video_gpu.rs        # D3D11 device/context/VideoProcessor & GPU compositing shaders
│       ├── cv.rs               # Windows PixelBuffer (CPU BGRA, NV12, GPU D3D11 texture, layered)
│       ├── cg.rs               # Display/window enumeration, DXGI Desktop Duplication, GDI/ClearType text
│       ├── wgc.rs              # Windows Graphics Capture for windows and games
│       ├── media_win.rs        # Media Foundation camera, file decoder, hardware/software encoders
│       ├── audio_win.rs        # WASAPI capture, desktop loopback, and process loopback
│       ├── aac.rs              # Media Foundation AAC-LC encoder
│       ├── gpu_win.rs          # DXGI adapter info and Windows PDH GPU engine utilization
│       ├── process.rs          # Process CPU/memory/system telemetry and thread QoS
│       ├── input.rs            # Low-level global mouse hook
│       ├── window.rs           # Embedded Win32 icon application
│       ├── fs.rs               # Disk space checks and atomic file swap
│       └── locale.rs           # Windows user locale query
└── vendor/gpui-pre/            # Patched GPUI 0.3.12 (see vendor/gpui-pre/PATCHES.md)
```

## Safety & Cross-Platform Boundary

- `src/main.rs` enforces `#![forbid(unsafe_code)]`. All Win32, COM, DirectX, DXGI, WASAPI, Media Foundation, and Objective-C/Metal FFI is isolated inside `crates/platform` with `#![deny(unsafe_op_in_unsafe_fn)]` and mandatory `// SAFETY:` comments.
- COM and Direct3D objects are never stored in `thread_local!` to prevent Windows Loader Lock deadlocks during thread teardown (`FlsCallback` / `DllMain`).
- Platform-divergent engine modules use `#[cfg(target_os = "macos")]` and `#[cfg(target_os = "windows")]` `#[path = "..."]` dispatch in `src/engine/mod.rs`, preserving macOS compilation and behavior while evolving the Windows studio backend.

## Windows GPU Pipeline Target Architecture (Phase 1)

```text
[DXGI Desktop Duplication] ──(D3D11 GPU Texture / Shared Handle)──┐
[WGC Window/Game Capture]  ──(D3D11 GPU Texture)──────────────────┤
[MF DXVA / NV12 Video]     ──(D3D11 NV12 Texture / Pooled NV12)───┼──▶ [D3D11 HLSL Compositor]
[MF Camera Capture]        ──(NV12 / YUY2 / BGRA Texture)─────────┤      │  (crop, scale, filter,
[Images / Text / Overlays] ──(Cached GPU Texture by buf ID)───────┘      │   blend, shape, xform)
                                                                         ▼
                                                       [Pooled GPU BGRA RenderTarget]
                                                             │                │
                                      ┌──────────────────────┘                └────────────────────┐
                                      ▼                                                            ▼
                        [D3D11 VideoProcessor]                                      [GPU Bilinear Preview Pass]
                        (BGRA → Pooled NV12/P010)                                   (Double-Buffered Staging)
                                      │                                                            │
                                      ▼                                                            ▼
                      [MFCreateDXGISurfaceBuffer]                                      [GPUI PreviewView]
                      (NVENC / QSV / AMF H.264/HEVC/AV1)
```

## Identified Baseline Bottlenecks (v0.4.1 / `5a8dadf`)

Audit of the `5a8dadf` codebase identified the following primary causes of the 58.5% 1-core CPU usage (vs OBS 25.6%) on the 1080p30 benchmark:
1. **Video decode to CPU RGB32 (`media_win.rs`)**: `VideoFileReader` requests `MFVideoFormat_RGB32`, forcing CPU YUV→RGB32 conversion, allocating an 8.3 MB `Vec<u8>` every frame, copying 8.3 MB, and running a 2M-pixel alpha loop on CPU.
2. **CPU scene compositing (`compositor_win.rs`)**: `deferred_program` rejects scaled, cropped, transparent, or shaped layers (including the 512→96 px PNG logo overlay), causing per-frame 8.3 MB `to_vec()` copies and CPU alpha blending.
3. **CPU preview downscaling + extra UI copy (`compositor_win.rs` + `main_view.rs`)**: `scale_bgra` runs scalar nearest-neighbor scaling on CPU (~3 MB allocation), followed by a second `.to_vec()` copy in `PreviewView::render`.
4. **Per-frame GPU texture & view allocation (`video_gpu.rs`)**: `GpuConverter::convert` calls `CreateTexture2D` and `CreateVideoProcessorOutputView` on every changed frame rather than pooling NV12 output surfaces.
5. **CPU BGRA→NV12 fallback by default (`media_win.rs`)**: `PHOENIX_LIVE_D3D11` is opt-in; when disabled, every frame runs CPU BGRA→NV12 conversion plus a 3.1 MB `MFCreateMemoryBuffer` copy.
6. **Display capture desktop cloning (`cg.rs`)**: When cursor capture is enabled, `DisplayCapturer` clones the full 8.3 MB desktop pixel buffer on CPU on every present.
