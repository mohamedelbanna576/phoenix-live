# Phoenix Live — Feature Matrix

Status states:
- **Implemented and verified**: Feature is implemented, wired to UI/backend/persistence where applicable, and verified by tests/hardware.
- **Implemented but awaiting verification**: Implemented in code, awaiting full end-to-end or target hardware verification.
- **Partially implemented**: Core foundation exists, but key capabilities or platform paths are incomplete.
- **Experimental**: Functional behind opt-in flags or awaiting broader hardware validation.
- **Missing**: Not yet implemented.
- **Blocked**: Cannot be implemented due to external platform/dependency constraint (blocker documented).
- **Platform-specific**: Implemented for one OS (macOS or Windows) only.

Last audited: 2026-12-16 · Branch `codex/windows-studio` · Baseline commit `5a8dadf`

## 1. Graphics & Compositing Pipeline

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| GPU-resident scene compositor | Missing (Phase 1 priority) | Implemented and verified (Metal) | Windows currently uses CPU BGRA rasterization (`compositor_win.rs`) with opt-in opaque native-size layer uploads (`PHOENIX_LIVE_D3D11=1`). |
| GPU-based BGRA → NV12 conversion | Experimental (`PHOENIX_LIVE_D3D11=1`) | Implemented and verified (Metal) | Windows uses `ID3D11VideoProcessor`; currently allocates output texture per frame and uploads BGRA from CPU. |
| Direct DXGI / IOSurface encoder submission | Experimental (`PHOENIX_LIVE_D3D11=1`) | Implemented and verified | Tested on NVIDIA RTX 4060 via `MFCreateDXGISurfaceBuffer`. |
| GPU texture pooling & frame recycling | Missing | Implemented and verified (`CVPixelBufferPool`) | Windows `BufferPool` is currently a heap-allocating placeholder (`win/cv.rs`). |
| GPU scaling, cropping, rotation, transforms | Missing (CPU nearest-neighbor) | Implemented and verified (Metal Lanczos-2) | Windows lacks rotation and uses CPU nearest-neighbor scaling. |
| GPU rounded corners, masks, borders, shadows | Partially implemented (CPU) | Implemented and verified (Metal) | Windows CPU compositor supports rounded/circle mask & borders; shadows not rendered on Windows. |
| GPU color correction & chroma/luma/color key | Missing | Missing | Planned in Phase 1 / Phase 5. |
| GPU transitions (Cut, Fade, Fade to Black) | Partially implemented (CPU) | Implemented and verified (Metal) | Swipe, Slide, Luma Wipe, Stinger planned in Phase 10. |
| Color management (BT.709 / BT.601 / BT.2100 / HDR) | Partially implemented | Partially implemented | BT.709 limited-range output supported; BT.601/BT.2100/HDR10/P010 planned. |
| GPU device-loss recovery & CPU fallback | Partially implemented | Implemented and verified | Encoder falls back to CPU conversion on DXGI failure; compositor device-reset recovery needed. |

## 2. Capture Sources

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Display capture (DXGI Desktop Duplication / SCK) | Implemented and verified | Implemented and verified | Windows reads back to CPU staging texture and clones full desktop buffer when cursor enabled. |
| Display capture (Windows Graphics Capture) | Missing | N/A | Planned alongside DXGI DD with auto-selection. |
| Window capture (WGC / PrintWindow) | Experimental (`PHOENIX_LIVE_WGC=1`) | Implemented and verified | PrintWindow default; opt-in WGC reads back CPU pixels. Needs GPU surface path, cursor toggle, exe matching. |
| Game capture source | Missing | Missing | Planned using supported WGC / DXGI paths in Phase 2. |
| Camera / video capture devices | Partially implemented | Implemented and verified | Media Foundation RGB32 reader works; resolution/FPS/format/properties/mirroring controls missing. |
| Local video playback (MP4, MOV, AVI, MKV) | Partially implemented | Implemented and verified | MP4/AVI stream-selection fixed; UI picker restricts extensions to MP4/MOV/M4V; lacks DXVA hw decode, seek/pause/speed/playlists. |
| Image sources (PNG, JPG, GIF, WebP, BMP) | Implemented and verified | Implemented and verified | Animated GIF/WebP playback & image slideshow missing. |
| Text & Countdown sources | Implemented and verified | Implemented and verified | Text from file, outlines, drop shadow, scroll planned. |
| Color / Gradient sources | Partially implemented (Solid color) | Partially implemented (Solid color) | Gradients missing. |
| Browser source (HTML/CSS/JS overlays) | Missing (stub on Windows) | Platform-specific (`WKWebView`) | `browser_win.rs` is a safe no-op; WebView2 implementation planned in Phase 3. |
| Chat / Chat Highlight / Twitch Alerts overlays | Implemented and verified | Implemented and verified | Native overlays for Twitch & YouTube. |
| Nested scenes & source groups | Missing | Missing | Planned in Phase 10. |
| Virtual camera output | Missing | Missing | Planned in Phase 2 / Phase 10. |

## 3. Audio Engine

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Microphone capture (WASAPI / AVFoundation) | Implemented and verified | Implemented and verified | Multi-mic support planned. |
| Desktop / system audio capture (WASAPI loopback) | Implemented and verified | Implemented and verified | Default render endpoint loopback. |
| Application-specific audio capture (process loopback) | Missing | Missing | Windows 10 20348+ / Win11 WASAPI Process Loopback planned in Phase 4. |
| Audio mixer (volume, mute, peak meters, clip detect) | Implemented and verified | Implemented and verified | Solo, monitoring, RMS, sync offset, balance, mono, push-to-talk, multi-track routing planned. |
| Voice DSP (80 Hz high-pass, compressor, lookahead limiter) | Implemented and verified | Implemented and verified | Noise gate, noise suppression, 3-band/parametric EQ, expander, de-esser, ducking planned. |
| AAC-LC encoding (48 kHz + 44.1 kHz) | Implemented and verified | Implemented and verified | Media Foundation AAC MFT on Windows (up to 192 kbps); AudioToolbox on macOS. |

## 4. Encoding, Recording & Streaming

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Hardware H.264 encoding (NVENC/QSV/AMF via MF / VT) | Implemented and verified | Implemented and verified | Verified on NVIDIA RTX 4060 Laptop GPU; Intel/AMD awaiting vendor hardware testing. |
| Software H.264 encoding | Implemented and verified | Implemented and verified | Microsoft Software H.264 MFT on Windows. |
| Hardware HEVC (H.265) encoding | Missing on Windows | Platform-specific (VideoToolbox) | Planned via MF HEVC hardware MFT discovery on Windows. |
| Hardware AV1 encoding | Missing | Missing | Planned via MF AV1 hardware MFT discovery on supported GPUs (RTX 40 series). |
| Rate control (CBR / VBR / ABR / CQP) | Partially implemented (CBR only on Win) | Implemented and verified (CBR/ABR) | Rate control dropdown disabled on Windows; VBR/CQP/preset/B-frames/multipass planned. |
| Crash-resistant MP4 recording (periodic `moov` checkpoints) | Implemented and verified | Implemented and verified | Verified 60/60 frames on codec/session switch with FFmpeg/FFprobe. |
| MKV / Fragmented MP4 / Remux / Pause-Resume | Missing | Missing | Planned in Phase 7. |
| Replay Buffer | Missing | Missing | Planned in Phase 7. |
| Multistream RTMP / RTMPS + Dynamic Bitrate + Auto-Reconnect | Implemented and verified | Implemented and verified | Independent horizontal + vertical canvases supported. |
| SRT / RIST / WHIP streaming | Missing | Missing | Planned in Phase 9. |
| Twitch & YouTube OAuth, Chat, Viewers, Enhanced Broadcasting | Implemented and verified | Implemented and verified | Requires OAuth client credentials at build/runtime. |

## 5. Studio Workflow, UI/UX, Diagnostics & Packaging

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Dual canvas (16:9 + 9:16 vertical) | Implemented and verified | Implemented and verified | Independent source layouts & outputs. |
| Interactive preview editing (move, resize, crop, snap, undo/redo) | Implemented and verified | Implemented and verified | Multi-select, Studio Mode (Preview/Program), Multiview, Projectors planned. |
| Stats & GPU diagnostics panel | Partially implemented | Implemented and verified | Windows currently reports 1-core CPU %, lacks GPU utilization/VRAM/render-time/encode-lag metrics. |
| Localization (Spanish, English, Arabic RTL) | Partially implemented (ES/EN) | Partially implemented (ES/EN) | Arabic localization & RTL support planned. |
| OBS Studio profile & scene importer (`--import-obs`) | Implemented and verified | Implemented and verified | Needs expanded Windows capture/filter mapping. |
| Windows packaging (ZIP + SHA-256 / Installer) | Partially implemented (ZIP only) | Implemented and verified (`.app` ZIP) | Windows installer (MSI/NSIS/Inno) planned in Phase 20. |
| GitHub Actions CI (Windows x64 + macOS arm64) | Implemented and verified | Implemented and verified | Run `49831245060` passed on `5a8dadf`; needs automated `cargo test` & lint steps in CI. |
