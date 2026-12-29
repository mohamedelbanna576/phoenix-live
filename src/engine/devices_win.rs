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
    pub executable: String,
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
    list_sources(false)
}

pub fn list_sources(include_minimized: bool) -> ShareableContent {
    let displays = platform::cg::enumerate_displays()
        .into_iter()
        .map(|d| DisplayInfo { id: d.id, uuid: d.uuid, width: d.width, height: d.height })
        .collect();
    let windows = platform::cg::enumerate_game_windows(include_minimized)
        .into_iter()
        .map(|w| WindowInfo { id: w.id, title: w.title, app: w.app, executable: w.executable, width: w.width, height: w.height })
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
    Game { executable: String, title: String, cursor: bool, fullscreen: bool },
    SystemAudio { path: Option<String>, gate: Arc<parking_lot::Mutex<bool>> },
}

/// A matching title alone is insufficient. Never guess between two windows
/// from the same executable and never fall back to capturing a monitor.
fn game_window(windows: &[platform::cg::WindowDesc], executable: &str, title: &str) -> Option<(u32, u32)> {
    if executable.is_empty() || title.is_empty() { return None; }
    let mut candidates = windows.iter().filter(|w| w.executable == executable && w.title == title);
    let first = candidates.next()?;
    (first.pid != 0 && candidates.next().is_none()).then_some((first.id, first.pid))
}

#[derive(Default)]
struct FullscreenCapture {
    bound: Option<(u32, u32)>,
    session: Option<(platform::cg::DisplayDesc, platform::cg::DisplayCapturer)>,
}

impl FullscreenCapture {
    fn suspend(&mut self, slot: &FrameSlot) -> Duration {
        slot.clear_live_frame();
        self.session = None;
        Duration::from_millis(if self.bound.is_some() { 80 } else { 500 })
    }

    fn tick(&mut self, executable: &str, title: &str, cursor: bool, slot: &FrameSlot,
            active: Option<&AtomicBool>, size: (u32, u32), fps: u32) -> Duration {
        use platform::cg::{DisplayCapture, DisplayCapturer, enumerate_game_windows, fullscreen_output, window_pid};
        let enabled = || active.is_none_or(|flag| flag.load(Ordering::Acquire));
        if !enabled() {
            return self.suspend(slot);
        }
        if self.bound.is_none() {
            self.bound = game_window(&enumerate_game_windows(true), executable, title);
        }
        let Some((id, pid)) = self.bound else { return self.suspend(slot) };
        // fullscreen_output already checks ownership on success. Only query
        // again on failure to distinguish a restart from a temporary focus loss.
        let Some(display) = fullscreen_output(id, pid) else {
            if window_pid(id) != pid {
                self.bound = None;
            }
            return self.suspend(slot);
        };
        let Some((_, capture)) = self.session.as_mut().filter(|(current, _)| current == &display) else {
            // Allow a newly foreground swap chain to present before sampling.
            slot.clear_live_frame();
            self.session = Some((display, DisplayCapturer::new()));
            return Duration::from_millis(80);
        };
        let result = capture.capture_game(&display, cursor, size.0, size.1);
        // Focus or monitor geometry can change while AcquireNextFrame/Map blocks.
        if !enabled() || fullscreen_output(id, pid).as_ref() != Some(&display) {
            return self.suspend(slot);
        }
        match result {
            DisplayCapture::Frame(frame) => slot.publish(frame),
            DisplayCapture::Unchanged => {}
            DisplayCapture::Unavailable => slot.clear_live_frame(),
        }
        // Align capture halfway between render ticks. Relative sleeps otherwise
        // accumulate scheduler jitter and occasionally race the compositor.
        let now = Instant::now();
        let (_, tick, next) = super::sys::video_ticks(now, fps.clamp(1, 60));
        let period = next - tick;
        let mut deadline = tick + period / 2;
        if deadline <= now + period / 4 {
            deadline += period;
        }
        deadline - now
    }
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

        if let ScreenTarget::SystemAudio { path, gate } = target {
            let loopback = audio.map(|input| {
                platform::audio_win::AudioCapture::start(path, true, move |samples, ch, rate| {
                    if let Some(guard) = gate.try_lock() && *guard {
                        push_audio(&input, samples, ch, rate);
                    }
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
                if let ScreenTarget::Game { executable, title, cursor, fullscreen } = &target {
                    if *fullscreen {
                        let mut game = FullscreenCapture::default();
                        while !stop.load(Ordering::Relaxed) {
                            let delay = game.tick(executable, title, *cursor, &slot, active.as_deref(),
                                (max_w_live.load(Ordering::Relaxed), max_h_live.load(Ordering::Relaxed)),
                                fps_live.load(Ordering::Relaxed));
                            let started = Instant::now();
                            while !stop.load(Ordering::Relaxed) && started.elapsed() < delay {
                                std::thread::sleep(delay.saturating_sub(started.elapsed()).min(Duration::from_millis(40)));
                            }
                        }
                        slot.clear_live_frame();
                        return;
                    }
                    while !stop.load(Ordering::Relaxed) {
                        if let Some((id, pid)) = game_window(&platform::cg::enumerate_windows(), executable, title)
                            && platform::cg::window_pid(id) == pid
                        {
                            let sink = slot.clone();
                            let result = platform::wgc::run_with_cursor(
                                id, *cursor, &stop, fps_live.clone(), active.clone(), move |frame| {
                                    if platform::cg::window_pid(id) == pid { sink.publish(frame); }
                                },
                            );
                            slot.clear_live_frame();
                            if let Err(err) = result {
                                log::warn!("Game capture could not start: {err}");
                            }
                        }
                        // Retry after a game restart. Keep shutdown responsive.
                        for _ in 0..40 {
                            if stop.load(Ordering::Relaxed) { return; }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                    return;
                }
                if let ScreenTarget::Window(hwnd) = &target
                    && platform::d3d_device::wgc_capture_enabled()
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
                        ScreenTarget::SystemAudio { .. } | ScreenTarget::Game { .. } => break,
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

#[test]
fn game_capture_reconnects_only_to_a_unique_matching_window() {
    let window = |id, path: &str, title: &str| platform::cg::WindowDesc {
        id, pid: id + 100, title: title.into(), app: "Game".into(),
        executable: path.into(), width: 640, height: 360,
    };
    let game = "C:/Games/Game.exe";
    let mut list = vec![window(1, "D:/Other/Game.exe", "Play"), window(2, game, "Launcher")];
    assert_eq!(game_window(&list, game, "Play"), None);
    list.push(window(3, game, "Play"));
    assert_eq!(game_window(&list, game, "Play"), Some((3, 103)));
    list.push(window(4, game, "Play"));
    assert_eq!(game_window(&list, game, "Play"), None);
    list.remove(2);
    assert_eq!(game_window(&list, game, "Play"), Some((4, 104)));
    assert_eq!(game_window(&list, "", "Play"), None);
}

#[test]
#[ignore = "requires Python with Tk and an interactive Windows desktop"]
fn game_source_rebinds_after_process_restart() {
    struct Fixture(std::process::Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let title = format!("Phoenix fixture {}", std::process::id());
    let launch = |color: &str| {
        let child = std::process::Command::new("python").args(["-c", r#"
import sys, tkinter as tk
root = tk.Tk()
root.title(sys.argv[1])
root.geometry("360x200+40+40")
root.configure(background=sys.argv[2])
root.after(20000, root.destroy)
root.mainloop()
"#, &title, color]).spawn().unwrap();
        Fixture(child)
    };
    let first = launch("#ff0000");
    let deadline = Instant::now() + Duration::from_secs(8);
    let executable = loop {
        if let Some(window) = platform::cg::enumerate_windows().into_iter()
            .find(|w| w.pid == first.0.id() && w.title == title)
        {
            break window.executable;
        }
        assert!(Instant::now() < deadline, "fixture did not open");
        std::thread::sleep(Duration::from_millis(100));
    };
    let slot = Arc::new(FrameSlot::default());
    let capture = ScreenCapture::start(
        ScreenTarget::Game { executable, title: title.clone(), cursor: false, fullscreen: false },
        Some(slot.clone()), None, &VideoSettings::default(), None,
    );
    let expect = |color: Option<[u8; 3]>| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let actual = slot.get().map(|frame| {
                let i = frame.height() / 2 * frame.stride() + frame.width() / 2 * 4;
                let data = frame.bgra();
                [data[i], data[i + 1], data[i + 2]]
            });
            if actual == color { return; }
            assert!(Instant::now() < deadline, "expected {color:?}, got {actual:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    expect(Some([0, 0, 255]));
    drop(first);
    expect(None);
    let _second = launch("#00ff00");
    expect(Some([0, 255, 0]));
    drop(capture);
}
