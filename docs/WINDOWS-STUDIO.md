# Windows studio preview

These switches apply to a local build from this branch. Use a Windows developer shell with the [build dependencies](DEVELOPMENT.md). Enable either switch separately to isolate problems.

```powershell
$env:PHOENIX_LIVE_D3D11 = "1"
$env:PHOENIX_LIVE_WGC = "1"
cargo run --release --locked
```

Set either value to `"0"` and restart to restore the corresponding default. The MP4 stream-selection fix is always active.

| Area | What to try | Limits |
| --- | --- | --- |
| D3D11 | Select hardware H.264. Check the log for `D3D11 BGRA to NV12 conversion active`. | SDR BT.709. BGRA still uploads from system memory. The encoder receives a DXGI NV12 surface directly. |
| Layers | Place opaque, native-size frames over an opaque full-canvas frame at integer coordinates. | Cropping, resizing, transparency, effects and shapes retain CPU composition. CPU readers can still request the flattened frame. |
| Window source | Select a window in the existing picker. Try a windowed application. | Windows Graphics Capture reads back pixels. The existing PrintWindow path handles startup failures. Exclusive fullscreen games remain unverified. |
| Video source | Add an MP4 with AAC and H.264 or an AVI with PCM and MJPEG. | The reader checks track types and selects the first video and audio tracks. Codec availability depends on Windows. |

## Reproduce the checks

Run on an interactive Windows desktop with a DXGI-aware H.264 hardware encoder. Supply a local video file with audio. Repeat the platform command with both formats.

```powershell
cargo test --workspace --locked -- --test-threads=1
$env:PHOENIX_LIVE_D3D11 = "1"
$env:PHOENIX_TEST_MEDIA = (Resolve-Path .\target\match\clip.mp4).Path
cargo test -p phoenix-live-platform --locked -- --include-ignored --test-threads=1
cargo test --locked repeated_publications_release_native_sessions -- --ignored
```

The platform tests compare NV12 values against the CPU converter, check overlay boundaries, require encoded packets and decode audio and video. The window test creates a small white window and checks the center pixel. It targets only that test window.

Before changing defaults, validate other GPU vendors, mixed adapters, game resizing and device loss. Repeat the [controlled benchmark](PERFORMANCE.md) on a release build before drawing conclusions about CPU usage.
