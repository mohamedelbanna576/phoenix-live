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
| GPU-resident scene compositor | Implemented on Windows | Implemented and verified (Metal) | D3D11 shaders render the program and downscale the preview. CPU fallback remains available. |
| GPU-based BGRA → NV12 conversion | Hardware tested on NVIDIA | Implemented and verified (Metal) | D3D11 video processing with pooled surfaces. |
| Direct DXGI / IOSurface encoder submission | Hardware tested on NVIDIA | Implemented and verified | DXGI surfaces can pass directly to a compatible encoder. |
| GPU texture pooling & frame recycling | Partially implemented | Implemented and verified (`CVPixelBufferPool`) | The Windows D3D11 path reuses textures. Software buffers still allocate. |
| GPU scaling, cropping, rotation, transforms | Implemented on Windows | Implemented and verified (Metal Lanczos-2) | D3D11 supports scaling, crop, rotation and horizontal or vertical flips. |
| GPU rounded corners, masks, borders, shadows | Partially implemented | Implemented and verified (Metal) | D3D11 handles masks and borders. Software rendering has fewer effects. |
| GPU color correction & chroma/luma/color key | Implemented on Windows | Missing | Source properties expose brightness, contrast, saturation, gamma, hue, sharpening and keying. Requires D3D11. |
| GPU transitions (Cut, Fade, Fade to Black) | Implemented on Windows | Implemented and verified (Metal) | Directional swipes, slides and luma wipe work on D3D11 and in the Windows CPU fallback. Stinger remains open. |
| Color management (BT.709 / BT.601 / BT.2100 / HDR) | Partially implemented | Partially implemented | BT.709 limited-range output supported; BT.601/BT.2100/HDR10/P010 planned. |
| GPU device-loss recovery & CPU fallback | Partially implemented | Implemented and verified | Encoder falls back to CPU conversion on DXGI failure; compositor device-reset recovery needed. |

## 2. Capture Sources

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Display capture (DXGI Desktop Duplication / SCK) | Implemented and verified | Implemented and verified | Windows reads back to CPU staging texture and clones full desktop buffer when cursor enabled. |
| Display capture (Windows Graphics Capture) | Missing | N/A | Planned alongside DXGI DD with auto-selection. |
| Window capture (WGC / PrintWindow) | Partially implemented | Implemented and verified | WGC is enabled by default with PrintWindow fallback at startup. Real game compatibility needs testing. |
| Game capture source | Experimental | Missing | Windowed WGC with cursor selection, unique executable and title matching, and restart recovery. Tested with a synthetic application. |
| Camera / video capture devices | Partially implemented | Implemented and verified | Media Foundation RGB32 reader works; resolution/FPS/format/properties/mirroring controls missing. |
| Local video playback (MP4, MOV, AVI, MKV) | Partially implemented | Implemented and verified | MP4/AVI stream-selection fixed; UI picker restricts extensions to MP4/MOV/M4V; lacks DXVA hw decode, seek/pause/speed/playlists. |
| Image sources (PNG, JPG, GIF, WebP, BMP) | Implemented and verified | Implemented and verified | Animated GIF/WebP playback & image slideshow missing. |
| Text & Countdown sources | Implemented and verified | Implemented and verified | Text from file, outlines, drop shadow, scroll planned. |
| Color / Gradient sources | Partially implemented (Solid color) | Partially implemented (Solid color) | Gradients missing. |
| Browser source (HTML/CSS/JS overlays) | Experimental (WebView2) | Platform-specific (WKWebView) | Windows supports visual overlays and custom CSS. Browser audio and interaction remain open. |
| Chat / Chat Highlight / Twitch Alerts overlays | Implemented and verified | Implemented and verified | Native overlays for Twitch & YouTube. |
| Nested scenes & source groups | Missing | Missing | Planned in Phase 10. |
| Virtual camera output | Missing | Missing | Planned in Phase 2 / Phase 10. |

## 3. Audio Engine

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Microphone capture (WASAPI / AVFoundation) | Implemented and verified | Implemented and verified | Multi-mic support planned. |
| Desktop / system audio capture (WASAPI loopback) | Implemented and verified | Implemented and verified | Default render endpoint loopback. |
| Application-specific audio capture (process loopback) | Experimental | Missing | WASAPI process loopback for one application tree, verified with simultaneous 440 and 880 Hz sources. |
| Audio mixer (volume, mute, peak meters, clip detect) | Implemented and verified | Implemented and verified | Solo, monitoring, RMS, sync offset, balance, mono, push-to-talk, multi-track routing planned. |
| Voice DSP (80 Hz high-pass, compressor, lookahead limiter) | Implemented and verified | Implemented and verified | Stereo gate, 2:1 expander and three-band EQ added in development. Noise suppression, parametric EQ, de-esser and ducking remain open. |
| AAC-LC encoding (48 kHz + 44.1 kHz) | Implemented and verified | Implemented and verified | Media Foundation AAC MFT on Windows (up to 192 kbps); AudioToolbox on macOS. |

## 4. Encoding, Recording & Streaming

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Hardware H.264 encoding (NVENC/QSV/AMF via MF / VT) | Implemented and verified | Implemented and verified | Verified on NVIDIA RTX 4060 Laptop GPU; Intel/AMD awaiting vendor hardware testing. |
| Software H.264 encoding | Implemented and verified | Implemented and verified | Microsoft Software H.264 MFT on Windows. |
| Hardware HEVC (H.265) encoding | Hardware dependent | Platform-specific (VideoToolbox) | Windows Media Foundation discovers HEVC encoders. Verify each vendor and driver independently. |
| Hardware AV1 encoding | Missing | Missing | Planned via MF AV1 hardware MFT discovery on supported GPUs (RTX 40 series). |
| Rate control (CBR / VBR / ABR / CQP) | Partially implemented | Implemented and verified (CBR/ABR) | Windows supports CBR and VBR. Additional controls still need device verification. |
| Crash-resistant MP4 recording (periodic `moov` checkpoints) | Implemented and verified | Implemented and verified | Verified 60/60 frames on codec/session switch with FFmpeg/FFprobe. |
| MKV / Fragmented MP4 / Remux / Pause-Resume | Missing | Missing | Planned in Phase 7. |
| Replay Buffer | Verified on Windows | Pending runtime verification | Bounded keyframe-aware MP4 saves with recording active. In-app shortcuts only. |
| Multistream RTMP / RTMPS + Dynamic Bitrate + Auto-Reconnect | Implemented and verified | Implemented and verified | Independent horizontal + vertical canvases supported. |
| SRT / RIST / WHIP streaming | Missing | Missing | Planned in Phase 9. |
| Twitch & YouTube OAuth, Chat, Viewers, Enhanced Broadcasting | Implemented and verified | Implemented and verified | Requires OAuth client credentials at build/runtime. |

## 5. Studio Workflow, UI/UX, Diagnostics & Packaging

| Feature | Windows | macOS | Notes |
| --- | --- | --- | --- |
| Dual canvas (16:9 + 9:16 vertical) | Implemented and verified | Implemented and verified | Independent source layouts & outputs. |
| Interactive preview editing (move, resize, crop, snap, undo/redo) | Implemented and verified | Implemented and verified | Multi-select, Studio Mode (Preview/Program), Multiview, Projectors planned. |
| Stats & GPU diagnostics panel | Partially implemented | Implemented and verified | Normalized CPU and PDH/DXGI telemetry are available. Detailed lag metrics remain open. |
| Localization (Spanish, English, Arabic RTL) | Partially implemented (ES/EN) | Partially implemented (ES/EN) | Arabic localization & RTL support planned. |
| OBS Studio profile & scene importer (`--import-obs`) | Implemented and verified | Implemented and verified | Needs expanded Windows capture/filter mapping. |
| Windows packaging (ZIP + SHA-256 / Installer) | Partially implemented (ZIP only) | Implemented and verified (`.app` ZIP) | Windows installer (MSI/NSIS/Inno) planned in Phase 20. |
| GitHub Actions CI (Windows x64 + macOS arm64) | Implemented and verified | Implemented and verified | Run `49831245060` passed on `5a8dadf`; needs automated `cargo test` & lint steps in CI. |
