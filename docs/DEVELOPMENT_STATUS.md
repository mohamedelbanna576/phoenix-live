# Phoenix Live — Development Status & Handoff

- **Repository**: `https://github.com/mohamedelbanna576/phoenix-live`
- **Release**: `v0.5.0`
- **Development pull request**: [#1](https://github.com/mohamedelbanna576/phoenix-live/pull/1) (`codex/windows-studio` → `main`, development branch)

## Fullscreen capture · 17 December 2026

Windows revision 7e4c773 passed 259 application and 12 platform tests, excluding the two external Twitch tests. The new [fullscreen source](WINDOWS-STUDIO.md#fullscreen-games) duplicates the selected monitor only while the selected window is foreground and fullscreen. Existing scenes continue using their window capture path. The D3D11 fixture and decoded MP4 test cover focus loss, minimized discovery, resume and exit. Real game compatibility and protection policies vary by title. The published OBS workload predates this change.

Revision 25a37a3 adds a preflight message for the waiting state. The release build succeeded and 259 application plus 12 platform checks passed with the interactive fullscreen case isolated and Twitch network tests excluded. The separate fullscreen rerun failed at the fixture's SetFullscreenState request with 0x887A0022 before game frames could be produced. The local release RTMP receiver connected during testing, but the fixture also lacked foreground focus for that trial. On a subsequent rerun with the fixture explicitly focused, DXGI reported fullscreen twice and FFmpeg decoded 76 red, 58 blank and 78 green frames. End-to-end fullscreen streaming remains unverified.

## Development snapshot · 16 December 2026

Windows build c883251 passed 257 application and 12 platform tests with zero failures. Two external Twitch network tests were excluded. See the [hardware fixtures and commands](WINDOWS-STUDIO.md) and [controlled OBS comparisons](PERFORMANCE.md). The downloadable v0.4.1 predates this branch.

- Verified BT.709 signaling and a red patch after correcting untagged MJPEG input.
- Tested window restart with a synthetic application and browser animation, CSS and transparency with a local WebView2 page.
- Verified process audio isolation using two simultaneous tones. The first run exposed invalid cleanup of a borrowed activation blob. The fix passed both the targeted repeat and the complete suite.
- Tested gate, expander and three-band EQ on known signals. Tested buffered MP4 saves during recording, failed destination recovery, decoding and independent stop behavior.
- Outstanding work includes GPU-resident capture and decode, device loss, actual games, remote overlay validation and browser audio, simultaneous routing, recording formats, Studio Mode and broader hardware coverage. Track scope in the [feature matrix](FEATURE_MATRIX.md) and [roadmap](ROADMAP.md).

## Build Environment (Windows 11 x64)

- **Rust**: 1.96.0 (`x86_64-pc-windows-msvc`)
- **Visual Studio**: VS Community MSVC `14.44.35207`
- **Windows SDK**: `10.0.26100.3916` via NuGet (`microsoft.windows.sdk.cpp` + `microsoft.windows.sdk.cpp.x64`)
- **Hardware**: Intel Core i7-13700H (20 logical processors), NVIDIA GeForce RTX 4060 Laptop GPU (driver 621.40), Intel Iris Xe Graphics (hybrid laptop)
- **WebView2 Runtime**: Installed (`159.0.4402.55`)
- **OBS Studio**: Installed at `D:\obs-studio\bin\64bit\obs64.exe`

## Historical Windows milestone at 234bc77

The branch now has a shared D3D11 compositor, preview downscaling, hardware video paths, WGC by default, PDH/DXGI telemetry, normalized CPU reporting and hardware-dependent HEVC recording. Windows source properties expose transforms, color adjustment, sharpening and keying. D3D11 and software composition both implement swipes, slides and luma wipe. Software composition does not reproduce the GPU-only filters.

### Verification

On the RTX 4060 Laptop test system, 250 application tests and 10 platform tests passed. Two Twitch network tests were excluded. The run included 50 local publication cycles and the synthetic WGC window. GPU transition tests checked endpoints and direction against solid-color fixtures. The HEVC recording test initially produced no decodable frames with a fixed 200 ms wait. It now waits for six encoded frames with an eight-second timeout and checks the file with FFprobe and FFmpeg. Three additional recording test runs passed with D3D11 forced off once and on twice. FFprobe reported 60 frames for the H.264 profile-change fixture.

## Historical baseline decisions at 5a8dadf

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
