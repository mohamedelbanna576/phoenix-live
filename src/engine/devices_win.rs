//! Windows capture backend: GDI display/window capture, Media Foundation cameras,
//! and WASAPI microphone + system audio loopback.

use super::audio::{AudioInput, SAMPLE_RATE};
use super::capture::{DisplayRef, FrameSlot};
use crate::config::VideoSettings;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub fn screen_permission() -> bool {
    true
}

pub fn request_screen_permission() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub uuid: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShareableContent {
    pub displays: Vec<DisplayInfo>,
    pub windows: Vec<WindowInfo>,
}

pub fn list_shareable() -> ShareableContent {
    let displays = platform::cg::enumerate_displays()
        .into_iter()
        .map(|d| DisplayInfo { id: d.id, uuid: d.uuid, width: d.width, height: d.height })
        .collect();
    let windows = platform::cg::enumerate_windows()
        .into_iter()
        .map(|w| WindowInfo { id: w.id, title: w.title, app: w.app, width: w.width, height: w.height })
        .collect();
    ShareableContent { displays, windows }
}

pub fn display_names() -> HashMap<u32, String> {
    platform::cg::display_names()
}

pub fn main_display_id() -> u32 {
    platform::cg::main_display_id()
}

pub fn list_cameras() -> Vec<DeviceInfo> {
    platform::media_win::list_cameras()
        .into_iter()
        .map(|c| DeviceInfo { id: c.id, name: c.name })
        .collect()
}

pub fn list_microphones() -> Vec<DeviceInfo> {
    platform::audio_win::list_microphones()
        .into_iter()
        .map(|m| DeviceInfo { id: m.id, name: m.name })
        .collect()
}

pub fn default_microphone() -> Option<DeviceInfo> {
    platform::audio_win::default_microphone().map(|m| DeviceInfo { id: m.id, name: m.name })
}

pub fn name_from_unique_id(_id: &str) -> Option<String> {
    None
}

pub fn set_hide_notifications(_on: bool) {}

#[derive(Clone, Debug)]
pub enum ScreenTarget {
    Display { display: DisplayRef, cursor: bool },
    Window(u32),
    SystemAudio,
}

fn push_audio(input: &AudioInput, samples: &[f32], channels: u32, rate: u32) {
    let ch = channels.max(1) as usize;
    let frames = samples.len() / ch;
    if frames == 0 {
        return;
    }
    if rate == SAMPLE_RATE {
        input.push_interleaved(samples, ch, None);
    } else {
        input.push_resampled(frames, rate, None, |i| {
            let l = samples[i * ch];
            let r = if ch >= 2 { samples[i * ch + 1] } else { l };
            [l, r]
        });
    }
}

pub struct ScreenCapture {
    cancelled: Arc<AtomicBool>,
    fps: Arc<AtomicU32>,
    max_w: Arc<AtomicU32>,
    max_h: Arc<AtomicU32>,
    thread: Option<std::thread::JoinHandle<()>>,
    _loopback: Option<platform::audio_win::AudioCapture>,
}

impl ScreenCapture {
    /// Updates capture FPS and max dimensions live without restarting the thread or DXGI session.
    pub fn update_video(&self, video: &VideoSettings) {
        self.fps.store(video.fps.clamp(1, 60), Ordering::Relaxed);
        self.max_w.store(video.width.max(1920), Ordering::Relaxed);
        self.max_h.store(video.height.max(1080), Ordering::Relaxed);
    }

    pub fn start(
        target: ScreenTarget,
        slot: Option<Arc<FrameSlot>>,
        audio: Option<Arc<AudioInput>>,
        video: &VideoSettings,
        active: Option<Arc<AtomicBool>>,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let fps = Arc::new(AtomicU32::new(video.fps.clamp(1, 60)));
        let max_w = Arc::new(AtomicU32::new(video.width.max(1920)));
        let max_h = Arc::new(AtomicU32::new(video.height.max(1080)));

        if let ScreenTarget::SystemAudio = target {
            let loopback = audio.map(|input| {
                platform::audio_win::AudioCapture::start(None, true, move |samples, ch, rate| {
                    push_audio(&input, samples, ch, rate);
                })
            });
            return Self { cancelled, fps, max_w, max_h, thread: None, _loopback: loopback };
        }

        let Some(slot) = slot else {
            return Self { cancelled, fps, max_w, max_h, thread: None, _loopback: None };
        };

        let stop = cancelled.clone();
        let fps_live = fps.clone();
        let max_w_live = max_w.clone();
        let max_h_live = max_h.clone();

        let thread = std::thread::Builder::new()
            .name("phoenix-live-capture".into())
            .spawn(move || {
                platform::process::set_thread_qos(platform::process::ThreadQos::UserInitiated);
                if let ScreenTarget::Window(hwnd) = &target
                    && std::env::var("PHOENIX_LIVE_WGC").as_deref() == Ok("1")
                {
                    let sink = slot.clone();
                    match platform::wgc::run(*hwnd, &stop, fps_live.clone(), active.clone(), move |frame| sink.publish(frame)) {
                        Ok(()) => return,
                        Err(error) => log::warn!("Windows Graphics Capture unavailable, using PrintWindow: {error}"),
                    }
                }
                // Stack-owned capturer ensures D3D11/DXGI COM interfaces drop BEFORE thread exit
                // (never in a thread_local! destructor under the Windows Loader Lock).
                let mut capturer = platform::cg::DisplayCapturer::new();
                let idle_interval = Duration::from_millis(1000);
                let mut cached_display = None;
                let mut last_enum = Instant::now() - Duration::from_secs(10);

                while !stop.load(Ordering::Relaxed) {
                    let tick_start = Instant::now();
                    let cur_fps = fps_live.load(Ordering::Relaxed).clamp(1, 60);
                    let cur_max_w = max_w_live.load(Ordering::Relaxed).max(64);
                    let cur_max_h = max_h_live.load(Ordering::Relaxed).max(64);
                    let interval = Duration::from_nanos(1_000_000_000 / u64::from(cur_fps));
                    let consuming = active.as_ref().is_none_or(|a| a.load(Ordering::Relaxed));

                    match &target {
                        ScreenTarget::Display { display, cursor } => {
                            if cached_display.is_none() || last_enum.elapsed() >= Duration::from_secs(3) {
                                last_enum = Instant::now();
                                let list = platform::cg::enumerate_displays();
                                let ids: Vec<u32> = list.iter().map(|d| d.id).collect();
                                let resolved = display
                                    .resolve(ids, |id| {
                                        list.iter().find(|d| d.id == id).map(|d| d.uuid.clone()).unwrap_or_default()
                                    })
                                    .or_else(|| list.first().map(|d| d.id));
                                cached_display = resolved.and_then(|id| list.into_iter().find(|d| d.id == id));
                            }
                            if let Some(desc) = &cached_display {
                                match capturer.capture(desc, *cursor, cur_max_w, cur_max_h) {
                                    platform::cg::DisplayCapture::Frame(frame) => slot.publish(frame),
                                    platform::cg::DisplayCapture::Unchanged => {}
                                    platform::cg::DisplayCapture::Unavailable => {}
                                }
                            }
                        }
                        ScreenTarget::Window(hwnd) => {
                            if let Some(frame) = platform::cg::capture_window(*hwnd) {
                                slot.publish(frame);
                            }
                        }
                        ScreenTarget::SystemAudio => break,
                    }

                    let wait = if consuming { interval } else { idle_interval };
                    let elapsed = tick_start.elapsed();
                    if let Some(rem) = wait.checked_sub(elapsed) {
                        let mut left = rem;
                        while !left.is_zero() && !stop.load(Ordering::Relaxed) {
                            // Wake promptly if FPS changed or preview resumed from idle.
                            if fps_live.load(Ordering::Relaxed) != cur_fps {
                                break;
                            }
                            if !consuming && active.as_ref().is_some_and(|a| a.load(Ordering::Relaxed)) {
                                break;
                            }
                            let step = left.min(Duration::from_millis(10));
                            std::thread::sleep(step);
                            left = left.saturating_sub(step);
                        }
                    }
                }
                drop(capturer);
            })
            .ok();

        Self { cancelled, fps, max_w, max_h, thread, _loopback: None }
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self._loopback.take();
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

pub struct AvCapture {
    cancelled: Arc<AtomicBool>,
    video: bool,
    thread: Option<std::thread::JoinHandle<()>>,
    _audio: Option<platform::audio_win::AudioCapture>,
}

impl AvCapture {
    pub fn camera(device_id: &str, slot: Arc<FrameSlot>, _canvas: (u32, u32), active: Arc<AtomicBool>) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let wanted = device_id.to_string();
        let thread = std::thread::Builder::new()
            .name("phoenix-live-camera".into())
            .spawn(move || {
                platform::process::set_thread_qos(platform::process::ThreadQos::UserInitiated);
                while !stop.load(Ordering::Relaxed) {
                    if !active.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    match platform::media_win::CameraReader::open(&wanted) {
                        Ok(mut reader) => {
                            log::info!("Camera opened: {wanted}");
                            while !stop.load(Ordering::Relaxed) {
                                if !active.load(Ordering::Relaxed) {
                                    std::thread::sleep(Duration::from_millis(25));
                                    continue;
                                }
                                match reader.read_frame() {
                                    Ok(Some(frame)) => slot.publish(frame),
                                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                                    Err(e) => {
                                        log::warn!("Camera read error ({wanted}): {e}");
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("Camera open error ({wanted}): {e}; retrying");
                        }
                    }
                    for _ in 0..80 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
            })
            .ok();
        Self { cancelled, video: true, thread, _audio: None }
    }

    pub fn microphone(device_id: Option<&str>, input: Arc<AudioInput>) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let capture = platform::audio_win::AudioCapture::start(
            device_id.map(String::from),
            false,
            move |samples, ch, rate| push_audio(&input, samples, ch, rate),
        );
        Self { cancelled, video: false, thread: None, _audio: Some(capture) }
    }

    pub fn needs_restart(&self, _follow_default: bool) -> bool {
        false
    }

    pub fn is_camera(&self) -> bool {
        self.video
    }
}

impl Drop for AvCapture {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self._audio.take();
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}
