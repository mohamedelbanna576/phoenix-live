# Changelog

All notable changes to Phoenix Live will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.5.2] — 2026-12-29

### Changed
- Skip redraws for hidden and minimized windows on Windows and poll device lists and GPU counters less often when the preview is hidden.
- Pause Windows file decoding when there is no preview or active output. Resume playback when needed.
- Avoid clearing preview buffers before a full overwrite and release duplicated GPU frames just before the next acquisition.
- Skip idle limiter processing after delayed samples drain, keeping the audio encoding clock active.

### Fixed
- Check that the fullscreen benchmark stays active throughout each measurement.

## [0.5.1] — 2026-12-29

### Changed
- Keep eligible Windows fullscreen frames on the GPU. An unmodified, opaque, full-size game layer can now go directly to the encoder.
- Limit Eco Preview to 30 fps during streaming and recording while retaining the selected output frame rate.
- Start the bitrate worker only when dynamic bitrate or Enhanced Broadcasting needs it.

### Fixed
- Align Windows file playback and fullscreen capture with the compositor clock to reduce repeated frames.
- Pace hidden media playback and recycle expired render surfaces sooner.

## [0.5.0] — 2026-12-17

### Added
- Capture windowed games with WGC or opt in to experimental fullscreen DXGI monitor capture. Notifications and overlays can appear.
- Save buffered MP4 replays during recording.
- Capture one application’s audio on supported Windows systems and adjust the microphone gate, expander and three-band EQ.
- Use muted WebView2 overlays, D3D11 composition, filters, transitions and hardware-dependent HEVC recording on Windows.
- Project audit documentation: `docs/ARCHITECTURE.md`, `docs/FEATURE_MATRIX.md`, `docs/ROADMAP.md`, `docs/TESTING.md`, `docs/KNOWN_ISSUES.md`, `docs/DEVELOPMENT_STATUS.md`, and `docs/development-progress.json`.
- Experimental Direct3D 11 BGRA → NV12 conversion and direct DXGI surface submission to hardware H.264 Media Foundation encoders (`PHOENIX_LIVE_D3D11=1`).
- Experimental Windows Graphics Capture (WGC) for window sources with PrintWindow fallback (`PHOENIX_LIVE_WGC=1`).
- GPU opaque native-size layer upload path (`PixelBuffer::opaque_layers`).
- Hardware integration tests for D3D11 surface conversion/encoding, WGC synthetic window capture, and multi-track MP4/AVI decoding.

### Fixed
- Media Foundation video file stream selection for MP4 containers where audio precedes video or extra tracks are present.
- Delayed H.264 hardware encoder frame delivery before closing Windows MP4 recordings (60/60 submitted frames preserved).

## [0.4.1] — 2026-12-16

### Added
- DXGI Desktop Duplication display capture with automatic GDI fallback on Windows.
- Hardware NVENC/QSV/AMF H.264 Media Foundation encoder support.
- Controlled Windows benchmark script (`scripts/benchmark-windows.py`) and verified comparison against OBS Studio 33.0.3 (`docs/PERFORMANCE.md`).

### Performance
- AVX2-accelerated BGRA → NV12 conversion on x64 Windows (39.8% faster conversion time).
- Unchanged frame reuse during preview resize.

### Fixed
- Eliminated DXGI black screen when switching between 60/30 FPS on Windows.
- Preserved cached window control hitboxes for Windows titlebar dragging and closing.
- Clean hardware encoder teardown and Windows release packaging.
