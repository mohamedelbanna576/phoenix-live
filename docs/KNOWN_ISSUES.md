# Known Issues & Limitations

> This document describes the earlier 5a8dadf baseline. See the [development handoff](DEVELOPMENT_STATUS.md) for subsequent Windows changes and verification.

Last updated: 2026-12-16 · Branch `codex/windows-studio`

## Active Limitations (Baseline `5a8dadf`)

1. **Windows scene composition still runs on CPU** (`src/engine/compositor_win.rs`):
   - Only opaque, unscaled, uncropped, unshaped integer-aligned layers bypass CPU flattening under `PHOENIX_LIVE_D3D11=1`.
   - Any transparent overlay (e.g., PNG logos, text, chat), scaled source, rounded corner, border, or transition falls back to CPU BGRA compositing.
2. **Windows Media Foundation video file decoding outputs CPU RGB32** (`crates/platform/src/win/media_win.rs`):
   - Causes software YUV→RGB32 conversion and 8.3 MB/frame heap allocation + alpha fixup on 1080p video sources.
3. **Per-frame GPU NV12 texture creation in D3D11 converter** (`crates/platform/src/win/video_gpu.rs`):
   - `GpuConverter::convert` allocates a fresh `ID3D11Texture2D` and `ID3D11VideoProcessorOutputView` on each changed frame instead of recycling from a pool.
4. **Display capture clones full frame when cursor is enabled** (`crates/platform/src/win/cg.rs`):
   - `DisplayCapturer` copies the entire 8.3 MB desktop BGRA buffer on CPU to preserve clean desktop pixels for cursor redraws.
5. **CPU metric in status bar reports single-core percentage** (`src/engine/core.rs`, `src/ui/main_view.rs`):
   - Reports `(cpu_time / dt) * 100` (e.g., 58.5% on a 20-thread CPU where Task Manager shows ~2.9%), which can mislead users.
6. **Windows GPU telemetry unavailable in UI** (`src/engine/gpu.rs`):
   - `device_utilization` returns `None` on non-macOS targets; Windows GPU panel hardcodes `CPU · BGRA` even when `PHOENIX_LIVE_D3D11=1` is active.
7. **Windows Browser Source unimplemented** (`src/engine/browser_win.rs`):
   - Browser source menu entry is hidden on Windows and `BrowserCapture::start` is a no-op stub.
8. **Windows Video Source file dialog rejects AVI/MKV/WebM** (`src/ui/dialogs.rs`):
   - `is_supported_video` only accepts `mp4`, `m4v`, `mov`, `qt`, `3gp`, `3g2`, even though Windows Media Foundation `VideoFileReader` also decodes AVI/MKV/WMV depending on installed codecs.
9. **Windows HEVC / AV1 encoding and rate control modes disabled** (`src/config.rs`, `src/ui/settings.rs`, `src/engine/video_encoder_win.rs`):
   - Only H.264 CBR is currently exposed on Windows.
10. **Hardware vendor validation coverage**:
    - Hardware encoding and D3D11 tests have been verified on NVIDIA GeForce RTX 4060 Laptop GPU (driver 621.40). Intel Quick Sync and AMD AMF hardware paths require verification on respective hardware.
11. **Build compiler warnings**:
    - 5 minor dead-code / unused-import warnings on Windows `cargo check` (`src/engine/sys.rs`, `src/config.rs`, `src/engine/audio.rs`, `src/engine/capture.rs`, `src/engine/gpu.rs`).
12. **CI workflow lacks automated `cargo test` step** (`.github/workflows/build.yml`):
    - Currently runs `node --check` and builds release binaries on Windows and macOS, but does not run `cargo test` or `cargo clippy` on pull requests.
