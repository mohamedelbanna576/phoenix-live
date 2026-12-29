# Phoenix Live vs OBS Studio on Windows

## Minimized video playback

The Windows renderer now skips hidden and minimized windows. With no preview, recording or live output, video playback pauses and resumes from the playback position when needed. The mixer can bypass idle limiter processing after its delayed samples have drained. Audio encoding still follows its normal timeline.

The [measurements](cpu-8623f7e.json) compare `033ea2c` and `8623f7e` in A/B/B/A order. Mean minimized process CPU changed from 1.06% to 0.01%. Use the same local 1080p60 MJPEG file with audio for both builds.

```powershell
python scripts/benchmark-idle-windows.py clip.avi old.exe new.exe --seconds 12 --output idle.json
```

In a separate exclusive fullscreen test, the previous build used 0.39%, the new build used 0.46% and OBS used 0.83% of total CPU. Each stream passed all 150 content checks. One 30-second run per application cannot establish a consistent ranking. The synthetic workload, receiver and encoder settings follow the exclusive fullscreen test below.

## Development CPU test

We compared the 0.5.1 executable with Windows build `033ea2c` using the exclusive DXGI scene below. The [raw results](cpu-033ea2c.json) include both executable hashes. Each build completed three 30-second windows after 12 seconds of warm-up. One interrupted baseline warm-up was repeated. All six streams delivered 1,800 frames with 150 verified game samples each.

The capture thread used a median of 28.6 million cycles per second, down from 44.4 million. We sampled its Windows thread cycle counter at both ends of each window. Clock speeds and scheduling affect this metric. Median process-tree CPU across 20 logical processors went from 0.52% to 0.54%. These runs do not establish a reduction in total CPU.

Windows now holds the duplicated GPU frame until the next acquisition and releases it on shutdown. Hidden previews poll GPU counters and device lists every five seconds while microphone failover checks continue each second. Preview copies also skip a redundant buffer clear.

For file playback, two runs per build with the same MJPEG input averaged about 1.94% total CPU for each build. An exploratory H.264 input run used 1.17% with higher GPU engine time. Changing the input codec is a separate trade-off.

### Battery spot check

One further 30-second run per app on battery, using the same laptop and the same 1080p60 target. These measurements are separate from the three-run medians. The first attempt continued counting after the fixture closed. We discarded it and extended the fixture lifetime for both apps. Each received stream passed all 150 checks for the car, with no freeze of 500 ms or longer.

| Metric | Development | OBS 33.0.3 |
| --- | ---: | ---: |
| Total CPU | 1.79% | 4.38% |
| Single logical processor | 35.8% | 87.6% |
| Private memory | 253.5 MiB | 378.2 MiB |
| Scene FPS | 396.7 | 630.13 |
| 1% low | 81.57 | 147.79 |
| Stream frames | 1800 | 1800 |

## Exclusive fullscreen · 0.5.1 · 29 December 2026

| Median | No capture | Phoenix Live 0.5.1 | OBS 33.0.3 |
| --- | ---: | ---: | ---: |
| Total CPU | — | 0.84% | 0.44% |
| Private memory | — | 247.4 MiB | 378.8 MiB |
| GPU engine time | — | 93.3 ms/s | 176.7 ms/s |
| Scene FPS | 1189.03 | 993.79 | 1168.64 |
| 1% low | 844.68 | 743.6 | 830.89 |
| Stream frames in 30 s | — | 1800 | 1800 |

The race fixture requested DXGI exclusive fullscreen and checked the swap chain and focus on every frame. Both apps streamed 1080p60 over local RTMP. Each setup ran three times for 30 seconds after a 12-second warm-up. Scene FPS measures uncapped Present calls in a synthetic workload. Results for commercial games can differ. Phoenix delivered 1,797, 1,800 and 1,801 video packets in the three windows, with a maximum gap of 50 ms. OBS delivered 1,800 in each with a maximum gap of 17 ms. OBS used less CPU and sustained higher scene FPS. Phoenix used less private memory and GPU engine time.

[Raw telemetry and hashes](fullscreen-v0.5.1.json) cover a Windows 11 laptop with a Core i7-13700H and RTX 4060 Laptop GPU. The 1% low is 1,000 divided by the mean of the slowest 1% of Present intervals in milliseconds. The display refresh rate does not limit Present calls in this fixture. No-capture numbers are the standalone scene. CPU, memory and GPU engine time refer to the streaming app process tree only.

Phoenix used DXGI monitor capture with the game in focus. OBS used Game Capture. Both clients were minimized. The target was NVIDIA H.264 High, 6,000 kbps CBR, two-second GOP, no B-frames and 48 kHz stereo AAC at 160 kbps. The scene was silent. Encoded silence used different bitrates. NVIDIA Media Foundation and NVENC P5 use different internal settings.

Every stream was decoded. A check at five samples per second found the cyan car in all 900 samples across six streams. FFmpeg detected no freeze lasting 500 ms. An independent focus-loss recording showed the test colors, a blank interval while minimized, then the second color after restoring fullscreen.

Use an interactive 1920×1080 desktop, close OBS and run from an x64 Visual Studio developer shell. Focus the test window when prompted. Interrupted runs are invalid.

```powershell
cargo build --release --locked
./scripts/test-fullscreen.ps1
python scripts/benchmark-windows.py --fps 60 --race --warmup 12 --duration 30 --output race.json
```

## File playback · 1080p60 · 29 December 2026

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

Windows 11, Core i7-13700H, 20 logical processors, RTX 4060 Laptop GPU. The 90-second source used MJPEG/PCM and a 96 px logo. Both apps sent local RTMP, NVIDIA H.264 High, CBR 6,000 kbps, 120-frame GOP, zero B-frames and 160 kbps stereo AAC at 48 kHz. Phoenix used Media Foundation and D3D11. OBS used NVENC P5, quarter-resolution multipass and no lookahead. System audio and microphone capture were disabled. GPU engine time can include concurrent work and does not represent GPU utilization.

Each run started with 10 seconds of warm-up. Per-process-tree samples covered the next 60 seconds. OBS memory varied with media decoding settings. The numbers below apply to the hardware decoding configuration only.

| Run | App | Total CPU | Private MiB | GPU ms/s | Video frames |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | phoenix | 1.69% | 296.4 | 379.9 | 3600 |
| 2 | obs | 1.62% | 724.1 | 623.6 | 3600 |
| 3 | obs | 1.32% | 730.1 | 635.5 | 3600 |
| 4 | phoenix | 2.00% | 302.0 | 386.4 | 3600 |
| 5 | phoenix | 1.57% | 304.2 | 468.5 | 3600 |
| 6 | obs | 1.58% | 722.5 | 639.9 | 3600 |

[All six runs and quality samples](benchmark-windows-aa14c87.json) include six time-matched crops per run below the logo. The maximum packet gap was 17 ms. No consecutive pair of 96 × 46 luma thumbnails had a mean absolute difference below 0.25. This check is specific to the moving test pattern. An earlier build repeated images despite a full packet count, which prompted the playback timing change.

### Two hours with Eco Preview

The [separate Phoenix-only test](soak-aa14c87.json) looped a 90-second file with the preview capped at 30 fps. Over 7,200 seconds it delivered 431,893 of 432,000 expected video packets (99.975%). The longest video gap was 217 ms. Three eight-second samples near the start, middle and end each decoded 480 frames with no detected freeze or silence lasting at least 500 ms. These spot checks do not establish uninterrupted motion across the whole session.

### Reproduce on Windows

Use the scripts from [the performance branch](https://github.com/mohamedelbanna576/phoenix-live/tree/perf/windows-1080p60/scripts) with a release build. Close OBS first. The interactive race above is separate from file playback.

```powershell
python scripts/benchmark-windows.py --fps 60 --obs-hw-decode --quality --output results.json
python scripts/soak-windows.py --duration 7200 --output soak.json
```

## Earlier 1080p30 build · 16 December 2026

[Phoenix c883251](https://github.com/mohamedelbanna576/phoenix-live/commit/c88325158cae395571385e136746a7c3d37249a5) ran against OBS Studio 33.0.3 on an i7-13700H and RTX 4060 Laptop GPU. Both used preview, the same MJPEG/PCM test pattern and 96 px logo, local RTMP, 1080p30 H.264 High, 6,000 kbps CBR, two-second keyframes, zero B-frames and 160 kbps stereo AAC at 48 kHz. Phoenix used D3D11 and NVIDIA Media Foundation. OBS used NVENC P5 with quarter-resolution multipass and lookahead off. An exact preset match is unavailable. Replay, application capture and extra inputs stayed off.

Each measurement followed ten seconds of warm-up and lasted one minute. The table follows execution order. Analysis of an earlier capture overlapped the first Phoenix attempt (1.14% total CPU). Its [metrics are retained](benchmark-windows-c883251.json) separately. Run 1 was repeated after run 6.

| Run | App | CPU (one core) | CPU (total) | RSS MiB | Private MiB | GPU ms/s | Video kbps |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | obs | 28.2% | 1.41% | 365.6 | 416.3 | 419.5 | 6000.0 |
| 3 | obs | 23.4% | 1.17% | 367.6 | 417.6 | 372.3 | 5999.8 |
| 4 | phoenix | 19.6% | 0.98% | 100.0 | 296.5 | 291.0 | 5998.0 |
| 5 | phoenix | 21.0% | 1.05% | 174.7 | 300.8 | 275.3 | 5998.1 |
| 6 | obs | 23.4% | 1.17% | 368.4 | 418.4 | 323.8 | 5999.8 |
| 1 | phoenix | 21.5% | 1.08% | 172.2 | 298.1 | 297.8 | 5997.5 |

Median total CPU was 1.05% vs 1.17%, resident memory 172.2 vs 367.6 MiB and private memory 298.1 vs 417.6 MiB. Phoenix used more threads (70.3 vs 48.6). Run 4 had unusually low resident memory at 100 MiB. Its private allocation was comparable to the other two runs. All three are included. GPU engine time sums concurrent engines. Every run delivered 1,800 video frames, with a maximum gap of 34 ms. FFmpeg found no freezes or silent intervals of at least 500 ms. CPU varies across sessions as the earlier results show.

### Sampled image fidelity

| Median of 18 crops per app | Phoenix | OBS |
| --- | ---: | ---: |
| SSIM | 0.99036 | 0.98870 |
| PSNR | 39.70 dB | 39.52 dB |

The [frame comparison](../scripts/compare-frames.py) takes the source frames at 20, 28, 36, 44, 52 and 60 seconds. It matches each to the nearest 96 × 46 luma thumbnail in the measurement window, checking that playback offsets stay within 100 ms of one another. This compensates for different playback start times. It converts full-range BT.601 MJPEG to limited BT.709 and compares the 1920 × 928 area below the logo with FFmpeg. Higher scores mean closer agreement on these samples. Nearest-frame selection favors close matches and can miss stutters. These small differences cannot establish a perceptual winner.

## After the BT.709 fix · 16 December 2026

[Release build 10047ef](https://github.com/mohamedelbanna576/phoenix-live/commit/10047ef1a109949f550b4175b2b646644b805b06) repeated the six runs below against OBS Studio 33.0.3 on the same i7-13700H / RTX 4060 laptop. The [data and hashes](benchmark-windows-10047ef.json) identify the exact inputs. Both used a moving MJPEG/PCM AVI and logo, preview on, local RTMP, 1080p30 NVIDIA H.264 High at 6,000 kbps CBR, a two-second GOP, zero B-frames and 48 kHz stereo AAC at 160 kbps. The first ten seconds were excluded. Each sample lasted one minute. Phoenix used D3D11 and Media Foundation. OBS used NVENC P5 with quarter-resolution multipass. Internal presets cannot be matched exactly.

| Run | App | CPU (one core) | CPU (total) | RSS MiB | Private MiB | GPU ms/s | Video kbps |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | phoenix | 30.2% | 1.51% | 170.1 | 296.3 | 169.9 | 5993.7 |
| 2 | obs | 38.1% | 1.91% | 367.7 | 423.7 | 410.4 | 6000.0 |
| 3 | obs | 27.4% | 1.37% | 361.9 | 414.5 | 447.1 | 6000.0 |
| 4 | phoenix | 24.8% | 1.24% | 170.8 | 300.4 | 277.5 | 5999.8 |
| 5 | phoenix | 25.1% | 1.26% | 170.9 | 296.4 | 274.6 | 6000.2 |
| 6 | obs | 31.1% | 1.55% | 367.4 | 417.6 | 305.5 | 6000.0 |

Median CPU across 20 logical processors was 1.26% for Phoenix and 1.55% for OBS. The ranges overlapped and both medians increased since the earlier session. Median RSS was 170.8 vs 367.4 MiB, private memory 296.4 vs 417.6 MiB and thread count 71.7 vs 48. GPU engine time sums activity across engines and can include concurrent work.

All six runs delivered 1,800 video frames with a maximum gap of 34 ms. FFmpeg found zero freezes or silent intervals of 500 ms or longer. FFprobe reported limited BT.709 in runs 1 and 2. At 18 seconds the 64 × 64 red patch at (180, 850) measured YUV 63/103/240 vs 62/102/240. This spot check confirms a smaller color discrepancy. Overall image quality, games, browser overlays, replay and application audio remain outside this workload.

## Before the BT.709 fix · 16 December 2026

[Phoenix 1750b33](https://github.com/mohamedelbanna576/phoenix-live/commit/1750b33c376d498641232462beaf1b652160532b) was compiled with the locked release profile and D3D11 enabled. OBS Studio 33.0.3 ran in a separate portable installation. The same MJPEG/PCM AVI and 96 × 96 logo, preview enabled, fed a local RTMP receiver on the i7-13700H and RTX 4060 Laptop GPU. The [run data](benchmark-windows-studio.json) includes SHA-256 hashes.

Each run had 10 seconds of warm-up and 60 seconds of measurement. Both applications used 1080p30, NVIDIA H.264 High, 6,000 kbps CBR, two-second keyframes, zero B-frames and 160 kbps stereo AAC at 48 kHz. Phoenix logged a hardware NVIDIA Media Foundation transform with direct DXGI input. OBS logged NVENC P5 with quarter-resolution multipass and lookahead off. Media Foundation does not expose an exact equivalent preset.

| Run | App | CPU (one core) | CPU (total) | RSS MiB | Private MiB | GPU ms/s | Video kbps |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | phoenix | 19.8% | 0.99% | 171.6 | 294.4 | 290.0 | 6007.9 |
| 2 | obs | 22.8% | 1.14% | 367.2 | 415.5 | 343.8 | 5999.7 |
| 3 | obs | 21.2% | 1.06% | 366.2 | 419.1 | 322.7 | 6000.0 |
| 4 | phoenix | 21.6% | 1.08% | 68.2 | 295.3 | 296.4 | 5997.6 |
| 5 | phoenix | 19.6% | 0.98% | 173.3 | 296.1 | 295.0 | 6004.1 |
| 6 | obs | 34.4% | 1.72% | 323.4 | 416.7 | 324.4 | 6000.2 |

Median total CPU was **0.99% vs 1.14%** and median RSS was **171.6 vs 366.2 MiB**. The difference in total CPU was 0.15 percentage points. Phoenix used more threads (71.7 vs 46.9). The unusual RSS drop in run 4 and CPU spike in run 6 are included. Three repetitions are insufficient to generalize to games, browser overlays, or other hardware.

FFprobe counted 1,800 frames in each measurement window, with a maximum timestamp gap of 34 ms. FFmpeg decoded all six streams without detecting freezes or silence lasting at least 0.5 seconds. A spot check at 18 seconds found the logo in both outputs. The test pattern was at different animation phases. The red patch at (180, 850) measured YUV 77/94/230 in Phoenix run 1 and 62/102/240 in OBS run 2. OBS signaled limited BT.709. Phoenix did not signal the color matrix. This comparison measures resource usage and frame delivery. Equal visual quality has not been established.

Use the reproduction steps below with the development executable and a separate output JSON. The comparison predates subsequent capture and color changes.

## Historical release benchmark · v0.4.1


16 December 2026 · [Phoenix Live 0.4.1](https://github.com/mohamedelbanna576/phoenix-live/releases/tag/v0.4.1) · OBS Studio 33.0.3

**OBS used 56.2% less CPU time. Phoenix Live used 46.9% less resident memory.** Both streamed the same moving video and logo over local RTMP at 1080p30 with NVIDIA H.264. These are medians of three 60-second runs per app on one Windows laptop.

| Metric | Phoenix Live 0.4.1 | OBS Studio 33.0.3 |
| --- | ---: | ---: |
| CPU time across 20 logical processors | 2.92% | 1.28% |
| CPU relative to one logical processor | 58.5% | 25.6% |
| Resident memory | 198.9 MiB | 374.4 MiB |
| Private memory | 270.6 MiB | 415.2 MiB |
| GPU engine time | 315.9 ms/s | 355.3 ms/s |
| Received video frames in 60 seconds | 1800 | 1800 |
| Received H.264 payload | 5997.6 kbps | 6000.0 kbps |
| Received AAC payload | 160.0 kbps | 160.0 kbps |
| Keyframe interval | 2.0 s | 2.0 s |
| Mean thread count | 63.1 | 46.6 |

## Individual runs

| Order | Application | CPU (one logical processor) | CPU (all 20) | RSS (MiB) | Private (MiB) | GPU (ms/s) | Frames | Longest video timestamp gap (ms) |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | Phoenix Live | 59.2% | 2.96% | 198.9 | 270.6 | 319.6 | 1800 | 34 |
| 2 | OBS Studio | 25.8% | 1.29% | 374.4 | 417.6 | 369.3 | 1800 | 34 |
| 3 | OBS Studio | 22.2% | 1.11% | 374.6 | 415.2 | 351.5 | 1800 | 34 |
| 4 | Phoenix Live | 58.5% | 2.92% | 199.0 | 271.7 | 315.9 | 1800 | 34 |
| 5 | Phoenix Live | 55.3% | 2.76% | 194.0 | 269.5 | 305.9 | 1800 | 34 |
| 6 | OBS Studio | 25.6% | 1.28% | 365.6 | 413.7 | 355.3 | 1800 | 34 |

[Run summaries and output checks in JSON](benchmark-windows.json)

## What the test measured

- **Hardware.** Windows 11, Intel Core i7-13700H with 20 logical processors, NVIDIA RTX 4060 Laptop GPU, driver 621.40.
- **Input.** A shared 90-second 1920 × 1080 moving FFmpeg test pattern with a 440 Hz stereo tone, decoded from MJPEG/PCM AVI. Both scenes place the same 512 px PNG at (36, 36) scaled to 96 × 96. Neither uses a microphone, camera or desktop capture.
- **Output.** One local RTMP destination, 1920 × 1080 at 30 fps, H.264 High, CBR target 6,000 kbps, two-second keyframes, no B-frames, stereo AAC at 48 kHz targeting 160 kbps. Phoenix uses the NVIDIA Media Foundation transform. OBS uses NVENC P5 with high-quality tuning, quarter-resolution multipass, adaptive quantization enabled and lookahead disabled. The two applications expose different encoder controls.
- **Sampling.** The real desktop apps ran one at a time, with preview enabled and a requested window size of 1600 × 1020. After the local receiver detected video, each run warmed up for 10 seconds and sampled the application process tree once per second for 60 seconds. Each row shows means over those samples. The table above takes medians across runs. OBS used an isolated portable copy and Phoenix used temporary profiles.
- **Output checks.** FFmpeg copied the incoming streams to FLV outside the measured process trees. The script counts packets and payload bytes in the media interval from 10 seconds inclusive to 70 seconds exclusive. It checks codec properties, keyframe timing, audio level and freezes of at least 500 ms. Received packet counts alone cannot establish unique rendered frames or equal picture quality.

Each of the six windows delivered 1,800 video frames, with no timestamp gap above 34 ms. The detector found no image freezes or audio silences lasting at least 500 ms (freeze threshold 0.001, silence threshold −50 dB). The received tone averaged −24.1 dB in every run.

## How to interpret the numbers

The one-processor figure divides CPU time in user and kernel mode by elapsed time. Dividing that figure by 20 estimates the share of total logical processor time. Task Manager can report different values. GPU engine time adds WDDM engine activity for the process tree. Engines can overlap, so this metric cannot tell you total GPU utilization or energy use. Memory figures use 1,048,576 bytes per MiB.

This workload includes video decoding, compositing, preview, encoding and RTMP delivery. It does not measure game capture, camera capture, internet stability, latency or perceptual quality. In a preliminary trial Phoenix reported a missing video source for the H.264/AAC MP4 test clip. We excluded that trial and used the same MJPEG/PCM file in both apps for all six runs. The older 0.4.0 test used desktop capture and a microphone with mismatched logo sizes. Its numbers cannot be used as a before-and-after comparison.

## Reproduce the comparison

Close OBS. Use Windows x64 with NVIDIA hardware encoding, Python 3.10+, psutil, FFmpeg with libx264 and ffprobe. Allow space for a portable OBS copy, test video and six received streams. Leave the desktop available for both apps. The Phoenix start control depends on the default layout and display scaling. A failed connection stops the run.

```powershell
python scripts/benchmark-windows.py --phoenix-exe .\dist\PhoenixLive-0.4.1-windows-x64\PhoenixLive.exe --warmup 10 --duration 60 --rounds 3 --output results.json
```

To repeat the development comparison with frame sampling, build the specific commit first. From the current branch run the following command with that executable. Leave the desktop idle. The optional analysis runs after measurement and writes per-frame results to the JSON file before removing temporary media.

```powershell
$env:PHOENIX_LIVE_D3D11 = "1"
python scripts/benchmark-windows.py --phoenix-exe .\target\release\phoenix-live.exe --quality --output results.json
```

[Benchmark script](../scripts/benchmark-windows.py) · [Back to the project](../README.md)

## Frame conversion in 0.4.1

Phoenix Live converts BGRA pixels to NV12 before submitting them to the Windows H.264 encoder. Version 0.4.1 lets the Rust compiler vectorize that operation for AVX2 on compatible x64 processors. Other processors keep the portable implementation. Frames that require scaling use a separate path.

| 1920 × 1080, full-size BGRA → NV12 | Time per frame |
| --- | ---: |
| Before · [040b585](https://github.com/mohamedelbanna576/phoenix-live/commit/040b5851b39f4ee8ca85fccb2a168e7d8fa7ca81) | 2.696 ms |
| [0.4.1](https://github.com/mohamedelbanna576/phoenix-live/tree/v0.4.1) · AVX2 | 1.623 ms |

The conversion took **39.8% less time** on an Intel Core i7-13700H. This measures only the conversion step. Capture, compositing, preview, encoding, audio and network work are outside the timer. A static scene can skip conversion entirely.

To reproduce it, open a Visual Studio Developer PowerShell at the repository root with stable Rust and full Git history available.

```powershell
.\scripts\benchmark-nv12.ps1
```

The [benchmark](../scripts/benchmark-nv12.ps1) compiles both implementations with the same compiler and `-O`. It verifies byte equality on a synthetic frame, warms the output buffers and alternates run order. Each result is the median of seven batches of 80 conversions. No screen or microphone access is needed.
