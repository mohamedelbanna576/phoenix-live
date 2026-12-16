# Performance on Windows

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

## Historical OBS comparison

The following figures come from the **0.4.0 development cycle**, before the 0.4.1 changes. They describe one device and scene. We have no new end-to-end CPU percentage for 0.4.1.

| Metric | Phoenix Live | OBS Studio 33.0.3 |
| --- | ---: | ---: |
| Resident memory | 178 MB | 464 MB |
| Private memory | 263 MB | 537 MB |
| GPU engine time per second | 208 ms | 345 ms |
| CPU time per second | 360 ms | 130 ms |
| CPU relative to one logical processor | 36% | 13% |
| Share of available CPU time across 20 logical processors | 1.80% | 0.65% |
| Threads | 65 | 52 |

**Reading the CPU numbers.** The script adds user and kernel CPU time for the app and its child processes, then divides by elapsed time. One fully busy logical processor is 100%. On this 20-thread machine, 36% divided by 20 gives 1.8% of available CPU time. This arithmetic does not account for core speed or power usage. Windows Task Manager may report different values.

**Setup.** Windows 11, Intel Core i7-13700H, RTX 4060 Laptop GPU, 16 GB RAM. Display capture, microphone, logo and text. H.264 NVENC at 1080p30, 6000 kbps CBR and AAC 160 kbps at 48 kHz. A local RTMP receiver counted 2,129 frames per application across the run. Sampling followed a 10-second warm-up and lasted 60 seconds. GPU time sums WDDM engine activity. The original script rendered the 512 px logo at 192 px in OBS and 96 px in Phoenix Live. The current script sets both to 96 px. Treat the historical comparison as approximate.

For a new comparison, review [the Windows benchmark](../scripts/benchmark-windows.py) first. It opens both apps in sequence and captures your primary screen and default microphone to a local RTMP receiver. Close OBS, clear sensitive content from the screen and use the same scene, power mode and display settings for each run. Pass the exact executable you want to measure.

```powershell
python scripts/benchmark-windows.py --phoenix-exe .\target\release\phoenix-live.exe --warmup 10 --duration 60
```

[Back to Phoenix Live](../README.md)
