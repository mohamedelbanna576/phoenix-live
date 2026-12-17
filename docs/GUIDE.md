# Phoenix Live guide

## Getting started

1. Open **Settings → Stream** (`Ctrl+,` on Windows / `⌘,` on macOS), paste the stream key of each platform and turn it on. For Twitch and YouTube, **Connect** can fill it in on builds with [OAuth credentials](DEVELOPMENT.md#platform-credentials). Use stream keys with the standard downloads.
2. Add sources with **+** in the Sources panel. Drag them in the preview to move and resize (they snap to edges and center; hold `Shift` to resize freely).
3. Hold **Start Streaming** until it fills up (or press `Ctrl+Shift+S` / `⇧⌘S`). Stopping works the same way.

macOS asks for camera, microphone and screen recording permission the first time each one is used.

## Shortcuts

| Windows | macOS | Action |
| --- | --- | --- |
| `Ctrl+Shift+S` | `⇧⌘S` | Start / stop streaming |
| `Ctrl+Shift+R` | `⇧⌘R` | Start / stop recording |
| `Ctrl+Shift+B` | `⇧⌘B` | Start / stop replay buffering (development) |
| `Ctrl+Shift+P` | `⇧⌘P` | Save a replay (development) |
| `Ctrl+1` … `Ctrl+9` | `⌘1` … `⌘9` | Switch scene |
| `Ctrl+,` | `⌘,` | Settings |
| `Ctrl+Z` / `Ctrl+Shift+Z` | `⌘Z` / `⇧⌘Z` | Undo / redo |
| `Ctrl+C` / `Ctrl+V` | `⌘C` / `⌘V` | Copy / paste a scene or source |
| Arrows | Arrows | Nudge the selected source |
| `Ctrl++` / `Ctrl+-` | `⌘+` / `⌘-` | Chat text size |

## Destinations

| Platform | Where to find the key | Notes |
| --- | --- | --- |
| YouTube | **Connect to YouTube**, or YouTube Studio → Go live | Supports HEVC on macOS |
| Twitch | **Connect to Twitch**, or Creator Dashboard → Settings → Stream | Up to 8500 kbps. Enhanced Broadcasting optional |
| Kick | Dashboard → Settings → Stream URL & Key | Use the server URL Kick gives you |
| Instagram | instagram.com → Create → Live video | Vertical. Audio is sent at 44.1 kHz, as Instagram requires |
| TikTok | LIVE Studio / LIVE Producer | Needs RTMP access on your account; paste the server URL too |
| X | Media Studio → Producer → Sources | Requires Premium |

The **Destinations** switches work mid-stream: turning one on joins it right away, turning one off asks first and the rest keep streaming. A destination that drops retries after 1, 2, 4 and 8 s, then every 10 s.

## Vertical canvas

Turn it on in **Settings → Video** (1080×1920, 720×1280 or 4:5). It has its own position, crop and visibility for every source, and is encoded separately. In **Settings → Stream**, pick which destinations get it (Instagram and TikTok switch to it automatically). The top bar switches which canvas the preview shows and edits. Recording always uses the main canvas.

**YouTube horizontal and vertical at once**: **Settings → Stream → Add YouTube vertical** creates a second YouTube output with its own key. It can go out as a separate live stream (YouTube shows it in the Shorts feed) or as part of the same one: in YouTube Studio's vertical preview, choose **Encoder** and that second key, then click **Go live** once both signals arrive. Chat follows both streams in the same panel, your messages go to both and viewer counts add up.

## Twitch

- **Connect to Twitch** (Settings → Stream → Twitch) opens the browser to authorize Phoenix Live; no password is ever typed in the app. The stream key, chat and stream info (title, category, tags, language) appear in the side panel.
- **Enhanced Broadcasting**: Twitch picks the qualities it wants; Phoenix Live encodes them and sends them over one connection. With **Dual Format** it also sends the vertical canvas.
- **Test mode**: Twitch receives the stream (Enhanced Broadcasting included) but doesn't publish it or notify followers. Check the result in Twitch Inspector.
- Chat moderation commands (`/ban`, `/slow`, `/raid`…) autocomplete as you type.

## YouTube

**Connect to YouTube** (Settings → Stream → YouTube) signs in with your Google account, fills in the server and key, and adds the live chat to the side panel while a stream is live.

## Chat

- Click a message to show it on stream, with its author's picture and emojis. Click it again (or its ✕ in the preview) to hide it.
- The **Chat** source shows the latest Twitch and/or YouTube messages on the canvas, in one of several styles (bubbles, panel, transparent, light) with adjustable text, colors and spacing. Without a live chat, the preview shows sample messages that never go out on stream.
- Messages removed by moderators disappear from the canvas too.

## Effects and sources

- **Effects** for any source with an image: rounded or circular mask, border, shadow and **background removal** for cameras on macOS (no green screen).
- **Scenes** switch with a cut, fade or fade through black, from 150 ms to 1.5 s.
- **Browser source** accepts HTTP(S) pages and local HTML files. Set width, height, target frame rate and custom CSS. Page audio stays muted. Windows development builds use the WebView2 Runtime and isolated temporary profiles. Use trusted overlays only. Browser URLs may contain tokens, so keep your configuration private.
- **Game capture (windowed)** on Windows uses Windows Graphics Capture. Open a windowed or borderless game, select it from the source picker and choose whether to include the cursor. The picker omits ambiguous matches. After restart, the executable path and window title must both match. If the game changes title between launches, select it again.
- **Fullscreen game (monitor)** on Windows captures the entire monitor while the selected game has focus and its client area fills the screen. Start the game first, switch to Phoenix, add the source, choose the game and switch back. A minimized game can appear in the picker. The preview can be blank while you configure it. The preflight warning explains that lower layers remain visible until you return to the game. Make a short local recording and check it before streaming.
- **Privacy** — notifications, overlays and other visible windows on that monitor can be captured. Disable notifications and hide private overlays. When Phoenix detects focus loss it clears the game layer, revealing any sources below. Use a safe background and keep unrelated screen sources out of the scene.
- If the game stays blank, check that the game is in the foreground and fills one display. Re-select it if the title or executable changed after restart. If the game or driver restricts duplication, try borderless mode with **Game capture (windowed)**. See [Windows test coverage](WINDOWS-STUDIO.md#fullscreen-games).

- **Screen captures leave out macOS notifications** (banners and Notification Center), so a private message never shows up on stream or in a recording. You still see them. Turn it off in Settings → General.

## Audio in the development build

On Windows, open **Settings → Audio**, enable system audio and choose **Application**. Select **Entire desktop** for default output or choose a windowed process and its children. Windows process loopback requires build 20348 or newer. Phoenix stores the executable path locally. If it cannot identify a unique process when connecting, it waits silently. Keep the window open. Microphone and media sources still mix independently.

Under **Microphone filters**, start with the gate off and all three EQ controls at 0 dB. Set the threshold just above your background level. Enable the 2:1 expander for softer attenuation below the threshold. The bands cross over at 200 Hz and 4 kHz. Watch the meter for clipping when boosting a band.

## Replay in the development build

Open **Settings → Recording → Replay buffer**. Set duration and encoded packet memory limit, then press **Start**. Buffering uses the recording encoder even when offline. The defaults are 30 seconds and 128 MiB. The limit can shorten clips at high bitrates. Clips start at a keyframe, so duration can vary.

Press **Save replay** in Controls to write an MP4 to the recording folder. Wait for the success notification before opening it. Each buffer supports one save at a time. Saving temporarily retains a copy of the packet references. Stopping the buffer discards unsaved content. Shortcuts apply while Phoenix has focus.

## Recording

Press `Ctrl+Shift+R` on Windows or `⇧⌘R` on macOS to record. Choose **Same as stream** under recording quality to reuse the video encoder. Higher quality settings use a separate encoder. The MP4 is finalized every few minutes, so a crash or power cut keeps everything up to that point. Recording stops cleanly if less than 2 GB of disk space is left.

## Staying live

- **Adaptive bitrate**: if your upload can't keep up, the bitrate drops until the network recovers, then climbs back. A single slow destination drops frames without hurting the others.
- Cameras, microphones, screen and system audio captures reopen by themselves if macOS stops them or a device is unplugged. A lost encoder session is recreated without cutting the stream.
- **Pre-flight checks** warn about a muted or silent mic, a black source or a destination without a key.
- **Controls → Resync audio and video** flushes the send queues and restarts from a keyframe.
- The status bar shows GPU usage and whether compositing and encoding really run on the GPU and hardware. Click it for details and one-click fixes.

## Importing from OBS

With Phoenix Live closed:

```sh
# Windows
phoenix-live.exe --import-obs --dry-run
phoenix-live.exe --import-obs

# macOS
"/Applications/Phoenix Live.app/Contents/MacOS/phoenix-live" --import-obs --dry-run
"/Applications/Phoenix Live.app/Contents/MacOS/phoenix-live" --import-obs
```

Imports the active OBS profile and scene collection: canvas, encoder, bitrates, recording folder, stream service, Aitum Multistream outputs, microphone and the main canvas's scenes and sources. Your previous settings are backed up first, and a report lists anything without an equivalent. `--obs-dir <folder>` reads another OBS installation.

## Files

- Settings: `%APPDATA%\PhoenixLive\config.json` (Windows) or `~/Library/Application Support/PhoenixLive/config.json` (macOS).
- Log: `%LOCALAPPDATA%\PhoenixLive\logs\phoenix-live.log` (Windows) or `~/Library/Logs/PhoenixLive/phoenix-live.log` (macOS).
