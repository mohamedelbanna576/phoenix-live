# Windows studio preview

These switches apply to a local build from this branch. Use a Windows developer shell with the [build dependencies](DEVELOPMENT.md). Enable either switch separately to isolate problems.

```powershell
$env:PHOENIX_LIVE_D3D11 = "1"
$env:PHOENIX_LIVE_WGC = "1"
cargo run --release --locked
```

Set either value to `"0"` and restart to disable that path. Remove the overrides to use the application defaults. The MP4 stream-selection fix is always active.

| Area | What to try | Limits |
| --- | --- | --- |
| D3D11 | Select hardware H.264. Check the log for `D3D11 BGRA to NV12 conversion active`. | SDR BT.709. CPU-backed BGRA sources still require uploads. The encoder receives a DXGI NV12 surface directly. |
| Layers | Open source properties to adjust rotation, flips, color, sharpening and chroma, color or luma keying. | These filters require D3D11. The software fallback supports simpler layers and directional transitions. CPU readers can still request the flattened frame. |
| Window source | Select a window in the existing picker. Try a windowed application. | Windows Graphics Capture reads back pixels. The existing PrintWindow path handles startup failures. Exclusive fullscreen games remain unverified. |
| Video source | Add an MP4 with AAC and H.264 or an AVI with PCM and MJPEG. | The reader checks track types and selects the first video and audio tracks. Codec availability depends on Windows. |

## Reproduce the checks

See the [guide](GUIDE.md) for replay and application audio. Install WebView2 Runtime, FFmpeg and FFprobe, and Python with Tk and winsound. The isolation test plays two quiet tones through an active audio endpoint. The browser test renders local HTML. The game test restarts a synthetic window. Run on an interactive Windows desktop with a DXGI-aware H.264 hardware encoder. Supply a local video file with audio. Repeat the platform command with both formats.

```powershell
cargo test --workspace --locked -- --test-threads=1
$env:PHOENIX_LIVE_D3D11 = "1"
ffmpeg -v error -f lavfi -i color=red:size=1280x720:rate=30 -frames:v 4 -c:v mjpeg -q:v 2 target/red-mjpeg.avi
$env:PHOENIX_TEST_RED = (Resolve-Path target/red-mjpeg.avi).Path
$env:PHOENIX_TEST_MEDIA = (Resolve-Path .\target\match\clip.mp4).Path
cargo test -p phoenix-live-platform --locked -- --include-ignored --test-threads=1
$env:PHOENIX_LIVE_MP4_OUT = Join-Path (Get-Location) "target/studio-codec-change.mp4"
cargo test --workspace --locked -- --include-ignored --skip network_tests --test-threads=1
ffprobe -v error -show_entries stream=nb_frames,duration $env:PHOENIX_LIVE_MP4_OUT
ffmpeg -v error -xerror -i $env:PHOENIX_LIVE_MP4_OUT -f null -
```

The platform tests compare NV12 values against the CPU converter, check overlay boundaries, require encoded packets and decode audio and video. The window test creates a small white window and checks the center pixel. It targets only that test window.

Before release, validate other GPU vendors, mixed adapters, game resizing and device loss. Repeat the [controlled benchmark](PERFORMANCE.md) on a release build before drawing conclusions about CPU usage.

## Recording regression check

A Windows test encodes 30 Main and 30 High profile H.264 frames in two successive encoder sessions and writes a single MP4. The original shutdown sequence discarded pending Media Foundation output. On the NVIDIA test machine the file contained 58 of the 60 submitted frames.

The encoder now forwards delayed output to the sink before shutdown. The test requires 60 video samples across two sample descriptions. The corrected file contained 60 frames and decoded without FFmpeg errors. Recording-only sessions keep the writer attached through encoder shutdown. Stopping a recording on a shared live encoder leaves streaming active.
