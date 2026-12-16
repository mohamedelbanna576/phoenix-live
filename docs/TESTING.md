# Phoenix Live — Testing Strategy & Verification Results

> This document describes the earlier 5a8dadf baseline. See the [development handoff](DEVELOPMENT_STATUS.md) for subsequent Windows changes and verification.

## Build Environment (Windows x64)

- **OS**: Windows 11 Pro x64 (Build 26300)
- **CPU**: 13th Gen Intel Core i7-13700H (14 cores, 20 logical processors)
- **GPUs**: NVIDIA GeForce RTX 4060 Laptop GPU (driver 32.0.16.2140 / 621.40) + Intel Iris Xe Graphics (driver 32.0.101.6790)
- **Toolchain**: Rust 1.96.0 (`x86_64-pc-windows-msvc`), Visual Studio Community MSVC 14.44, Windows SDK 10.0.26100 via NuGet
- **Verification tools**: FFmpeg, FFprobe, Python 3.11 + `psutil`, OBS Studio (`obs64.exe`)

## Test Commands

### Standard Automated Suite
```powershell
cargo test --workspace --locked -- --test-threads=1
```

### Hardware & Interactive Desktop Integration Tests (Windows)
```powershell
$env:PHOENIX_LIVE_D3D11 = "1"
$env:PHOENIX_LIVE_WGC = "1"
$env:PHOENIX_TEST_MEDIA = (Resolve-Path .\target\bench-probe\clip.mp4).Path
cargo test -p phoenix-live-platform --locked -- --include-ignored --test-threads=1

$env:PHOENIX_LIVE_MP4_OUT = Join-Path (Get-Location) "target/studio-codec-change.mp4"
cargo test --workspace --locked -- --include-ignored --skip network_tests --test-threads=1
ffprobe -v error -show_entries stream=nb_frames,duration $env:PHOENIX_LIVE_MP4_OUT
ffmpeg -v error -xerror -i $env:PHOENIX_LIVE_MP4_OUT -f null -
```

### Headless End-to-End Selftest & Frame Timing Profile
```powershell
$env:PHOENIX_LIVE_FRAME_TIMINGS = "1"
.\target\release\phoenix-live.exe --selftest --1080p30 --secs 10 --video .\target\bench-probe\clip.avi
```

### Head-to-Head OBS Benchmark
```powershell
python scripts/benchmark-windows.py --phoenix-exe .\target\release\phoenix-live.exe --warmup 10 --duration 60 --rounds 3 --output results.json
```

## Baseline Verification Log (`5a8dadf`, 2026-12-16)

| Suite | Passed | Failed | Ignored | Skipped | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `cargo test --workspace --locked -- --test-threads=1` (phoenix-live) | 244 | 0 | 6 | 0 | Clean baseline before Phase 1 changes |
| `cargo test --workspace --locked -- --test-threads=1` (phoenix-live-platform) | 1 | 0 | 3 | 0 | Ignored tests are hardware/desktop/media opt-in |
| GitHub Actions Run `49831245060` (`5a8dadf`) | 3 jobs | 0 | 0 | 1 (Release) | `Check release version and web scripts`, `Windows (x64)`, `macOS (Apple Silicon)` all passed |
