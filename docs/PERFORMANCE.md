# Phoenix Live vs OBS Studio on Windows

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
