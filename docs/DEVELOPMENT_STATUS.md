# Phoenix Live — Development Status & Handoff

- **Repository**: `https://github.com/mohamedelbanna576/phoenix-live`
- **Current branch**: `codex/windows-studio`
- **Current Pull Request**: [#1](https://github.com/mohamedelbanna576/phoenix-live/pull/1) (`codex/windows-studio` → `main`, open, mergeable)
- **Last verified baseline commit**: `5a8dadfe10bf5a6bf3ab0a22bb524eb5504e3368`
- **Latest CI run on baseline**: Run `49831245060` — **Success** (Windows x64, macOS Apple Silicon, JS/version validation all green)
- **Current phase**: Phase 1 — Complete D3D11 GPU Acceleration
- **Completed phases**: Phase 0 (Project Audit & Documentation)

## Build Environment (Windows 11 x64)

- **Rust**: 1.96.0 (`x86_64-pc-windows-msvc`)
- **Visual Studio**: VS Community MSVC `14.44.35207`
- **Windows SDK**: `10.0.26100.3916` via NuGet (`microsoft.windows.sdk.cpp` + `microsoft.windows.sdk.cpp.x64`)
- **Hardware**: Intel Core i7-13700H (20 logical processors), NVIDIA GeForce RTX 4060 Laptop GPU (driver 621.40), Intel Iris Xe Graphics (hybrid laptop)
- **WebView2 Runtime**: Installed (`159.0.4402.55`)
- **OBS Studio**: Installed at `D:\obs-studio\bin\64bit\obs64.exe`

## Active Technical Decisions

1. **Native D3D11 GPU Compositor (Phase 1)**:
   - Implement a shared multithreaded `D3dStudioDevice` matched to the hardware encoder adapter LUID, with clean device-lost recovery and automatic CPU fallback.
   - Compile HLSL vertex/pixel shaders via `d3dcompiler_47` (`Win32_Graphics_Direct3D_Fxc`) to composite BGRA and NV12 layers directly into a pooled GPU BGRA8 render target — supporting scaling (bilinear + Lanczos-2 downscale), crop, rotation, flip, opacity, rounded/circle masks, borders, drop shadows, color correction, chroma/color/luma key, and GPU transitions.
   - Convert the GPU BGRA render target directly into pooled NV12 textures using `ID3D11VideoProcessor` (BT.709/BT.601 studio & full range) and submit zero-copy DXGI surfaces to hardware encoders.
   - Generate preview frames on the GPU using a dedicated bilinear downscale pass into a double-buffered staging ring to avoid pipeline stalls and eliminate CPU scaling.
2. **NV12 / DXVA Video Decoding**:
   - Upgrade `VideoFileReader` to decode via D3D11 DXVA / NV12 rather than CPU RGB32, eliminating 8.3 MB/frame CPU allocations, YUV→RGB32 CPU conversion, and per-pixel alpha loops.
3. **Zero-Readback GPU Display & Window Capture**:
   - Keep DXGI Desktop Duplication and WGC frames on GPU textures (with hybrid cross-adapter handling and GPU cursor overlay) instead of cloning 8.3 MB desktop buffers on CPU.
4. **Accurate System Telemetry & Stats UI**:
   - Report Task-Manager-comparable normalized CPU usage (`cpu_time / (dt * logical_cpus)`) by default, alongside optional single-core diagnostic, Windows PDH GPU utilization (3D / Video Encode / Video Decode), VRAM usage, render time, and active GPU pipeline status.

## Exact Test Results (Baseline `5a8dadf`)

- `cargo check --workspace --locked`: Passed (0 errors, 5 warnings)
- `cargo test --workspace --locked -- --test-threads=1`: **245 passed, 0 failed, 9 ignored** (244 in `phoenix-live`, 1 in `phoenix-live-platform`)
- Release build (`cargo build --release --locked`): In progress for baseline measurement

## Next Implementation Tasks (Priority Order)

1. Establish release-build baseline benchmark & frame timings on `5a8dadf` (with and without `PHOENIX_LIVE_D3D11=1`).
2. Implement native D3D11 HLSL GPU compositor (`crates/platform/src/win/d3d_compositor.rs` + `video_gpu.rs` + `cv.rs`) with texture pooling, NV12 input sampling, GPU effects/masks/borders/shadows/transitions, and GPU preview downscale.
3. Upgrade `VideoFileReader` (`media_win.rs`) to DXVA / NV12 output with buffer pooling and support AVI/MKV/WebM in UI picker.
4. Upgrade DXGI Desktop Duplication (`cg.rs`) and WGC (`wgc.rs`) for GPU-resident frames and zero-copy cursor overlay.
5. Upgrade `H264Encoder` + add Windows HEVC/AV1 hardware encoder discovery, real rate control (CBR/VBR/CQP), and default-on D3D11/WGC with settings toggle and automatic fallback.
6. Upgrade Stats UI (`engine/core.rs`, `engine/gpu.rs`, `ui/gpu.rs`, `ui/main_view.rs`) with normalized CPU %, Windows PDH GPU/VRAM metrics, and real D3D11 pipeline status.
7. Implement WASAPI Process Loopback (app-specific audio capture), expanded audio DSP (noise gate, EQ, expander, audio monitoring), WebView2 real browser source, and Replay Buffer + MKV/fMP4 recording.
8. Run full automated + hardware + stress tests and controlled head-to-head OBS Studio release benchmark; update `README.md`, `docs/PERFORMANCE.md`, and push milestones to GitHub.
