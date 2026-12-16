# Development

Use stable Rust on Windows 10/11 (64-bit) or macOS 14+ (Apple Silicon). For Windows, install the Visual Studio C++ build tools and Windows SDK.

```sh
cargo run --release            # run
cargo test                     # tests
./scripts/package-windows.ps1  # Windows: build dist/PhoenixLive.exe and zip package
sh ./scripts/bundle.sh         # macOS: build dist/Phoenix Live.app, sign and install
python scripts/make-icon.py    # regenerate pixel-art Phoenix Live icons (.ico, .icns, .png)
sh ./scripts/licenses.sh       # regenerate THIRD_PARTY_LICENSES.md after changing dependencies
sh ./scripts/release.sh X.Y.Z  # publish a macOS release
```

`bundle.sh` signs with the **Developer ID Application** certificate in your keychain, or else the first code-signing identity (or `PHOENIX_LIVE_SIGN_IDENTITY`), so macOS keeps camera, mic and screen permissions between builds. If Phoenix Live is open, the new build is installed as soon as you quit it.

## Platform credentials

Twitch and YouTube sign-in need OAuth apps of your own. They are not in the code, so a fork can't present itself as this app. Put them in `.env.local` (ignored by git); `build.rs` embeds them at compile time:

```sh
PHOENIX_LIVE_TWITCH_CLIENT_ID=...
PHOENIX_LIVE_YOUTUBE_CLIENT_ID=...
PHOENIX_LIVE_YOUTUBE_CLIENT_SECRET=...
```

Environment variables with the same names work too, at build time or at run time. If you create `.env.local` after a build, `touch build.rs`.

- **Twitch**: register an app at [dev.twitch.tv/console/apps](https://dev.twitch.tv/console/apps) with client type **Public** (`http://localhost` works as redirect URL). Sign-in uses the OAuth device code flow.
- **YouTube**: create an OAuth client of type **Desktop app** in [Google Cloud Console](https://console.cloud.google.com/apis/credentials), enable **YouTube Data API v3** and add your account as a test user. The secret of a desktop client is not confidential. It can also be set in **Settings → Stream**. The live chat is polled (5 quota units per request, 10,000 a day by default): every 4 s while busy, up to 12 s when quiet.

## Releases

```sh
sh ./scripts/release.sh 0.4.2     # example for a new, unused version
sh ./scripts/release.sh --dry-run   # only build and zip the current version in dist/
```

[GitHub Actions](../.github/workflows/build.yml) builds both platforms. Pushing a version tag matching `Cargo.toml` publishes the packages and SHA-256 files. The macOS build on a hosted runner is signed ad hoc and cannot pass the in-app updater’s Developer ID and notarization checks.

For a notarized build, run `sh ./scripts/release.sh X.Y.Z` on the maintainer’s Mac. The script builds, signs and notarizes the app, then pushes the commit and tag and creates a GitHub release with the signed ZIP, checksum and release notes. CI preserves existing assets when it adds the Windows build.

It needs, on that Mac:

- The **Developer ID Application** certificate, with its private key, in the login keychain.
- notarytool credentials in the keychain, saved once from an App Store Connect API key of the same team (the `.p8` can be deleted afterwards):

  ```sh
  xcrun notarytool store-credentials phoenix-live --key AuthKey_XXXXXXXXXX.p8 --key-id XXXXXXXXXX --issuer <issuer-id>
  ```

  To use another profile name, set `PHOENIX_LIVE_NOTARY_PROFILE`.
- `PHOENIX_LIVE_TWITCH_CLIENT_ID` in `.env.local` (see above), and `gh` signed in with push access to `mohamedelbanna576/phoenix-live`.

Without the certificate or the profile, `--dry-run` still builds an ad-hoc signed app, but `release.sh` refuses to publish it.

### How the app updates

Update checks use the public GitHub API. Private releases require a signed-in browser and cannot be discovered automatically. Windows release builds check for the x64 Windows package and open the release page for manual installation.

On macOS, the installed app asks GitHub (`mohamedelbanna576/phoenix-live`) for the latest release when it opens and every 6 hours (**Settings → General → Check for updates**, or **Phoenix Live → Check for Updates…**). If it's newer, an **Update** button shows up in the title bar. Clicking it (never while streaming or recording) downloads the zip, checks its SHA-256 and requires the app inside to be signed by the same Developer ID team and notarized by Apple, so neither GitHub nor the network can slip in another app. The app then quits and relaunches itself with `--finish-update`, which waits for it to close, swaps the new bundle into place in one atomic step (`renamex_np`) and opens it. The swap happens only after the app quits because macOS revokes the permissions of a running app whose bundle changes on disk. If the app can't be replaced from where it is (translocated or not writable), the button opens the release page instead.

The profile remembers the last version that opened it (`last_version`). When a newer one opens it, the app reads the notes of every release in between from GitHub and shows them as a timeline, so skipping versions loses nothing. Profiles saved before that field existed count as coming from 0.4.0. Without network, it tries again the next time.

The download and verification have a network test (`cargo test -- --ignored downloads_and_verifies_the_latest_release`), and `PHOENIX_LIVE_UPDATE_FROM` (see Diagnostics) rehearses the whole update against the latest release.

## Website

[`web/`](../web) is the Phoenix Live website: plain HTML, CSS and JS, served as static assets.

## Diagnostics

The app logs to `%LOCALAPPDATA%\PhoenixLive\logs\phoenix-live.log` on Windows or `~/Library/Logs/PhoenixLive/phoenix-live.log` on macOS (`PHOENIX_LIVE_LOG_DIR` to change it). `PHOENIX_LIVE_CONFIG_DIR` uses an alternative settings folder.

`PHOENIX_LIVE_UPDATE_FROM=0.1.0` makes the app look for updates as if it were that version, to rehearse an update against the latest release.

`PHOENIX_LIVE_FAULTS` simulates failures to rehearse recovery (seconds after each capture starts; each happens once): `screen-stop`, `camera-stall`, `mic-stall`.

```sh
open -n -a "/Applications/Phoenix Live.app" --env PHOENIX_LIVE_FAULTS=screen-stop=15,camera-stall=20,mic-stall=25
```

End-to-end test without the UI (composites, encodes, records and streams):

```sh
cargo run -- --selftest --secs 5 rtmp://127.0.0.1:1935/live
cargo run -- --selftest --list    # detected displays, windows, cameras and microphones
PHOENIX_LIVE_FRAME_TIMINGS=1 cargo run --release -- --selftest --1080p60 --secs 10   # per-frame timings
```

Selftest options: `--hevc`, `--software`, `--flv`, `--camera`, `--mic`, `--display`, `--window <id>`, `--video <path>`, `--browser <url>`, `--effects`, `--remove-bg`, `--vertical`, `--late-vertical`, `--preview-vertical`, `--transition`, `--snapshot <file.png>`.

Long-running tests:

```sh
cargo test --locked day_long_recording -- --ignored                        # 26 h of accelerated recording index
cargo test --locked repeated_publications_release_native_sessions -- --ignored   # 50 stream/record start-stops
cargo test --release ui_frame_costs -- --ignored --nocapture               # CPU per window repaint
```

## How it stays light

- Windows reuses unchanged BGRA frames, scales previews separately and checks for AVX2 support before NV12 conversion. See [the measurements](PERFORMANCE.md).
- On macOS, capture, compositing, preview and encoding share the same IOSurface buffers: video never goes through the CPU. The Metal compositor writes NV12, the format the encoder takes.
- An unchanged scene isn't recomposited; a still web page doesn't count as a change.
- Expensive work only exists while used: the vertical encoder, person segmentation and each web page. With no preview, stream or recording, screen capture drops to 1 fps and the camera eventually stops.
- The preview renders at its on-screen size and pauses when the window is hidden. Window panels are cached views, so neither preview frames nor meters rebuild them (`vendor/gpui-pre` carries two GPUI performance patches, see its `PATCHES.md`).
- On macOS, text, countdowns and chat messages are rasterized with CoreGraphics, off the compositing thread.
- Own RTMP/RTMPS client and MP4/FLV muxers, no ffmpeg. Each destination writes straight from the shared packet buffer.
- Chat clients and dropped destinations sleep until there is something to do.

## Architecture

```
src/
  config.rs            persistent settings (scenes, sources, destinations, output)
  i18n.rs              English / Spanish UI text
  engine/
    core.rs            compositing thread (two canvases, transitions), encoding, adaptive bitrate, stats
    compositor.rs      Metal → NV12 compositing (masks, borders, shadows, person cutout)
    segment.rs         background removal with Vision
    browser.rs         browser source (offscreen WKWebView)
    devices.rs         ScreenCaptureKit (screen, window, audio) and AVFoundation (camera, mic)
    video_encoder.rs   VideoToolbox (H.264 / HEVC)
    enhanced.rs        Twitch Enhanced Broadcasting (multitrack Enhanced RTMP)
    audio.rs           mixer and AAC (AudioToolbox)
    rtmp.rs, flv.rs    RTMP(S) client, FLV / AMF0
    output.rs          multistream fan-out with reconnection
    recorder.rs        MP4 / FLV recording
  twitch/              OAuth (device code), Helix API, IRC chat, chat commands
  youtube/             OAuth (PKCE, local port), Data API, chat polling
  ui/                  GPUI interface
vendor/gpui-pre/       GPUI 0.3.12 with performance patches (see its PATCHES.md)
crates/platform/       safe wrappers over macOS frameworks: all `unsafe` FFI lives here
```

The app crate has no `unsafe` code: `src/main.rs` declares `#![forbid(unsafe_code)]`. Everything that needs it lives in `crates/platform`, with a `SAFETY` comment on every block (`cargo clippy -p phoenix-live-platform -- -W clippy::undocumented_unsafe_blocks`).

## Translations

Every visible string carries both languages next to the code that uses it: `tr("Escenas", "Scenes")` for fixed text and `trf!("{n} fuentes", "{n} sources")` for formatted text. Tests run in Spanish. Logs and the `--selftest` / `--import-obs` command-line output are not translated.

## Third-party licenses

[`THIRD_PARTY_LICENSES.md`](../THIRD_PARTY_LICENSES.md) lists the licenses of every Rust crate in the app, the Lucide icons (ISC) and the trademark notice for platform logos; `bundle.sh` copies it into the app. Regenerate it with `sh ./scripts/licenses.sh` (needs `cargo install --locked cargo-about --features cli`). `vendor/gpui-pre` is a copy of GPUI (Apache-2.0) with the changes described in its `PATCHES.md`.
