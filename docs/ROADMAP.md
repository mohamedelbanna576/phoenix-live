# Phoenix Live — Engineering Roadmap

## Phase 0 — Complete Project Audit & Continuity (Done)
- Verify git branch (`codex/windows-studio`), PR #1, GitHub Actions CI, local build toolchain, and test suite.
- Document architecture, feature matrix, known issues, testing plan, and persistent handoff status.
- Establish release-build baseline measurements for `codex/windows-studio` before Phase 1 changes.

## Phase 1 — Complete D3D11 GPU Acceleration (Active — Highest Priority)
- Shared multithreaded `D3dStudioDevice` matched to hardware encoder adapter LUID with hybrid-GPU safety and device-lost recovery.
- Native D3D11 HLSL scene compositor supporting BGRA + NV12 inputs, hardware bilinear/Lanczos downscaling, cropping, rotation, flip, opacity, rounded/circle masks, borders, drop shadows, color correction, chroma/color/luma key, and GPU transitions.
- Pooled NV12 output textures + `ID3D11VideoProcessor` with color-space metadata (BT.709 / BT.601 / BT.2100, video & full range) and direct `MFCreateDXGISurfaceBuffer` submission to hardware encoders.
- Hardware DXVA / NV12 media decoding in `VideoFileReader` (eliminating 8.3 MB CPU RGB32 allocations and software color conversion).
- GPU-resident DXGI Desktop Duplication and WGC window capture (eliminating CPU readbacks and 8.3 MB cursor-clone copies).
- GPU-downscaled preview with double-buffered staging readback and reduced UI copy overhead.
- Expose hardware acceleration settings in UI and enable verified D3D11 + WGC paths by default with automatic fallback and manual override.

## Phase 2 — Professional Capture System
- Display capture: DXGI DD + WGC backend selection, multi-monitor mixed-DPI/HDR support, cursor toggle, disconnect & resolution-change recovery.
- Window capture: WGC default with PrintWindow fallback, client-area capture, cursor toggle, executable/window identity matching, safe restart recovery.
- Validate the existing windowed WGC and fullscreen DXGI sources with real D3D11, D3D12 and Vulkan titles across adapters and display modes.
- Camera capture: resolution/FPS/format (NV12/YUY2/MJPEG) selection, mirror/rotate, hotplug reconnection.
- Additional sources: gradients, animated images, image slideshows, text-from-file, nested scenes.

## Phase 3 — Real Embedded Browser Source (Windows)
- WebView2-based offscreen/composition browser source supporting remote URLs, local HTML files, custom CSS, transparent backgrounds, configurable resolution/FPS, refresh/no-cache, shutdown-when-hidden, and browser audio capture.

## Phase 4 — Professional Audio Engine
- WASAPI Process Loopback (application-specific audio capture: game-only, browser-only, Discord-only, include/exclude).
- Multi-mic / multi-device capture with hotplug & default-device tracking.
- Audio monitoring (monitor-only, monitor-and-output, monitoring device selection), solo, stereo balance, mono downmix, sync offset, push-to-talk / push-to-mute, multi-track routing.
- Real-time-safe DSP chain: noise gate, noise suppression, expander, 3-band/parametric EQ, de-esser, ducking/sidechain, configurable compressor & limiter.

## Phase 5 — Video Effects & Filters
- Per-source filter stack (reordering, enable/disable, presets, copy/paste, persistence): chroma key, color key, luma key, color correction, sharpen, blur, LUTs, crop/pad, scroll, HDR tone mapping.

## Phase 6 — Media Playback & Decoding
- Full container/codec discovery & diagnostics, hardware DXVA decoding, pause/resume/seek/speed controls, playlists, rotation/color metadata, clean EOS handling.

## Phase 7 — Professional Recording & Replay Buffer
- Crash-resistant MKV / fragmented MP4 / hybrid MP4 output, auto-remux MKV→MP4, recording pause/resume, filename templates, file splitting (time/size), multi-track audio.
- Keyframe-aware encoded Replay Buffer (configurable duration & memory limit, hotkey save without interrupting stream/recording).

## Phase 8 — Professional Encoding
- Hardware encoder discovery across NVIDIA NVENC, Intel QSV, AMD AMF (H.264, HEVC, AV1) + software fallback.
- Real rate control (CBR, VBR, ABR, CQP), presets, tuning, B-frames, lookahead, multipass, psycho-visual tuning, GPU selection.

## Phase 9 — Professional Streaming
- SRT / WHIP protocols alongside RTMP/RTMPS, stream delay, bandwidth test, per-destination bitrate/resolution, connection diagnostics.

## Phase 10 — Scenes & Studio Mode
- Studio Mode (independent Preview & Program with manual/quick transitions), Swipe/Slide/Luma Wipe/Stinger transitions, multi-select, align/distribute/snap/safe-area guides, source groups, nested scenes, multiview & projectors.

## Phase 11 & 12 — UI/UX Polish & Professional Stats Window
- Task-Manager-comparable normalized CPU % as primary default (with optional 1-core diagnostic).
- Real Windows GPU utilization (3D / Video Encode / Video Decode), VRAM, render time, frame-time percentiles, render/encode/network lag, active backend telemetry.
- Themes, workspace layouts and auto-configuration wizard.

## Phase 13–20 — Automation, Profiles, Stability, Full OBS Benchmark & Installer
- Local authenticated WebSocket remote control API, global hotkeys, automatic scene switcher.
- Multiple profiles & scene collections, export/import, automatic backups, expanded OBS importer.
- Comprehensive 18-scenario OBS Studio benchmark suite with FFmpeg/FFprobe verification and quality metrics (SSIM/PSNR/VMAF).
- Automated CI tests/lints, Windows installer + portable ZIP, SHA-256 checksums, release workflow.
