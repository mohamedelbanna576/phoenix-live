//! Capture the selected window only, including GPU-rendered windowed games.
use super::cv::PixelBuffer;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    settings::*,
    window::Window,
};

struct Handler {
    fps: Arc<AtomicU32>,
    active: Option<Arc<AtomicBool>>,
    publish: Box<dyn Fn(PixelBuffer) + Send>,
    last: Option<Instant>,
}

impl GraphicsCaptureApiHandler for Handler {
    type Flags = Self;
    type Error = String;
    fn new(ctx: Context<Self>) -> Result<Self, String> {
        Ok(ctx.flags)
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), String> {
        let idle = self
            .active
            .as_ref()
            .is_some_and(|a| !a.load(Ordering::Relaxed));
        let rate = if idle {
            1
        } else {
            self.fps.load(Ordering::Relaxed).clamp(1, 60)
        };
        let period = Duration::from_nanos(1_000_000_000 / u64::from(rate));
        if self
            .last
            .is_some_and(|t| t.elapsed() + Duration::from_millis(1) < period)
        {
            return Ok(());
        }
        let (w, h) = (frame.width() as usize, frame.height() as usize);
        if !(2..=8192).contains(&w) || !(2..=8192).contains(&h) {
            return Ok(());
        }
        self.last = Some(Instant::now());
        let mut buffer = frame.buffer().map_err(|e| e.to_string())?;
        let pixels = buffer
            .as_nopadding_buffer()
            .map_err(|e| e.to_string())?
            .to_vec();
        if let Some(frame) = PixelBuffer::new_bgra(w, h, pixels) {
            (self.publish)(frame);
        }
        Ok(())
    }
}

/// Run on the screen source's worker, keeping the session bound to one HWND.
/// After a close never resolve an old HWND to a different application.
pub fn run(
    hwnd: u32,
    stop: &AtomicBool,
    fps: Arc<AtomicU32>,
    active: Option<Arc<AtomicBool>>,
    publish: impl Fn(PixelBuffer) + Send + 'static,
) -> Result<(), String> {
    let window = Window::from_raw_hwnd(hwnd as usize as *mut _);
    if hwnd == 0 || (!cfg!(test) && !window.is_valid()) {
        return Err("window is ineligible for WGC".into());
    }
    let settings = Settings::new(
        window,
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        Handler {
            fps,
            active,
            publish: Box::new(publish),
            last: None,
        },
    );
    let control = Handler::start_free_threaded(settings).map_err(|e| e.to_string())?;
    while !stop.load(Ordering::Relaxed) && !control.is_finished() {
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Err(error) = control.stop() {
        log::warn!("Window capture ended: {error}");
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn capture_synthetic_window() -> anyhow::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    // SAFETY: create and destroy a private white STATIC window on the same thread.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Phoenix capture test"),
            WS_POPUP | WS_VISIBLE | WINDOW_STYLE(6),
            20,
            20,
            320,
            180,
            None,
            None,
            None,
            None,
        )?
    };
    let id = window.0 as usize as u32;
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = stop.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        run(
            id,
            &cancel,
            Arc::new(AtomicU32::new(30)),
            None,
            move |frame| {
                let _ = tx.try_send(frame);
            },
        )
    });
    let start = Instant::now();
    let mut white = false;
    while start.elapsed() < Duration::from_secs(5) && !worker.is_finished() {
        // SAFETY: pump only the synthetic window on its owner thread.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(window), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        if let Ok(frame) = rx.recv_timeout(Duration::from_millis(10)) {
            let mid = frame.height() / 2 * frame.stride() + frame.width() / 2 * 4;
            if frame.bgra()[mid..mid + 3] == [255, 255, 255] {
                white = true;
                break;
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    // SAFETY: window remains owned by this test.
    unsafe {
        DestroyWindow(window)?;
    }
    worker.join().unwrap().map_err(anyhow::Error::msg)?;
    anyhow::ensure!(white, "no white frame received");
    Ok(())
}
