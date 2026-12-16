//! Windows Graphics Capture (WGC) for GPU-rendered windows and games.
//!
//! Uses a cached staging texture + pooled frame buffers instead of per-frame staging texture
//! allocation, avoiding GPU stalls and `VirtualAlloc` page faults.

use super::cv::{BytesPool, PixelBuffer};
use std::ffi::c_void;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Interface;
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    settings::*,
    window::Window,
};

struct CachedStaging {
    device_raw: usize,
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
}

struct Handler {
    fps: Arc<AtomicU32>,
    active: Option<Arc<AtomicBool>>,
    publish: Box<dyn Fn(PixelBuffer) + Send>,
    last: Option<Instant>,
    staging: Option<CachedStaging>,
    bytes_pool: Arc<BytesPool>,
}

// SAFETY: `Handler` is moved onto windows-capture's worker thread and only accessed on that
// single callback thread (`staging` is created and dropped on the capture thread).
unsafe impl Send for Handler {}

impl Handler {
    /// Copies the captured WGC D3D11 texture using a cached staging texture and `BytesPool`.
    fn copy_frame_fast(&mut self, frame: &mut Frame, w: usize, h: usize) -> Option<PixelBuffer> {
        let (wu, hu) = (w as u32, h as u32);
        // SAFETY: `frame.as_raw_texture()` returns a live `#[repr(transparent)]` COM
        // `ID3D11Texture2D` pointer valid for the duration of `on_frame_arrived`.
        unsafe {
            let raw_tex_ref = frame.as_raw_texture();
            debug_assert_eq!(
                std::mem::size_of_val(raw_tex_ref),
                std::mem::size_of::<*mut c_void>()
            );
            let raw_ptr = *(raw_tex_ref as *const _ as *const *mut c_void);
            if raw_ptr.is_null() {
                return None;
            }
            let src_tex = ID3D11Texture2D::from_raw_borrowed(&raw_ptr)?;
            let device: ID3D11Device = src_tex.GetDevice().ok()?;
            let ctx = device.GetImmediateContext().ok()?;
            let dev_raw = device.as_raw() as usize;

            let needs_new = self
                .staging
                .as_ref()
                .is_none_or(|s| s.device_raw != dev_raw || s.width != wu || s.height != hu);
            if needs_new {
                self.staging = None;
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: wu,
                    Height: hu,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex = None;
                device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
                self.staging = Some(CachedStaging {
                    device_raw: dev_raw,
                    width: wu,
                    height: hu,
                    texture: tex?,
                });
            }
            let staging = &self.staging.as_ref()?.texture;
            ctx.CopyResource(staging, src_tex);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let pitch = mapped.RowPitch as usize;
            let row_bytes = w * 4;
            let buf = if !mapped.pData.is_null() && pitch >= row_bytes {
                let mut pixels = self.bytes_pool.take(row_bytes * h);
                let src_base = mapped.pData.cast::<u8>();
                if pitch == row_bytes {
                    std::ptr::copy_nonoverlapping(src_base, pixels.as_mut_ptr(), row_bytes * h);
                } else {
                    for y in 0..h {
                        std::ptr::copy_nonoverlapping(
                            src_base.add(y * pitch),
                            pixels.as_mut_ptr().add(y * row_bytes),
                            row_bytes,
                        );
                    }
                }
                PixelBuffer::new_bgra_pooled(w, h, pixels, true, Arc::clone(&self.bytes_pool))
            } else {
                None
            };
            ctx.Unmap(staging, 0);
            buf
        }
    }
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

        if let Some(buf) = self.copy_frame_fast(frame, w, h) {
            (self.publish)(buf);
            return Ok(());
        }

        // Fallback to windows-capture's built-in staging helper if raw texture readback failed.
        let mut buffer = frame.buffer().map_err(|e| e.to_string())?;
        let raw = buffer.as_nopadding_buffer().map_err(|e| e.to_string())?;
        let mut pixels = self.bytes_pool.take(raw.len());
        pixels.copy_from_slice(raw);
        if let Some(buf) =
            PixelBuffer::new_bgra_pooled(w, h, pixels, true, Arc::clone(&self.bytes_pool))
        {
            (self.publish)(buf);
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
    run_with_cursor(hwnd, false, stop, fps, active, publish)
}

/// Same as `run`, with configurable cursor visibility for window/game capture.
pub fn run_with_cursor(
    hwnd: u32,
    capture_cursor: bool,
    stop: &AtomicBool,
    fps: Arc<AtomicU32>,
    active: Option<Arc<AtomicBool>>,
    publish: impl Fn(PixelBuffer) + Send + 'static,
) -> Result<(), String> {
    let window = Window::from_raw_hwnd(hwnd as usize as *mut _);
    if hwnd == 0 || (!cfg!(test) && !window.is_valid()) {
        return Err("window is ineligible for WGC".into());
    }
    let cursor = if capture_cursor {
        CursorCaptureSettings::WithCursor
    } else {
        CursorCaptureSettings::WithoutCursor
    };
    let settings = Settings::new(
        window,
        cursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        Handler {
            fps,
            active,
            publish: Box::new(publish),
            last: None,
            staging: None,
            bytes_pool: BytesPool::new(4),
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
