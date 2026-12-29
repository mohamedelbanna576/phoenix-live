//! Windows displays, windows, GDI screen/window capture, and text rasterization.

use super::cv::{BytesPool, GpuTexturePool, PixelBuffer};
use super::d3d_device::{D3dStudioDevice, gpu_acceleration_enabled};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
    IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DISPLAY_DEVICEW, DT_CALCRECT,
    DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EnumDisplayDevicesW,
    EnumDisplayMonitors, FF_DONTCARE, FONT_CHARSET, FW_BOLD, FW_NORMAL, GetDC, GetMonitorInfoW,
    HALFTONE, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW, OUT_TT_PRECIS, ReleaseDC, SRCCOPY, SelectObject,
    SetBkColor, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GetCursorInfo, GetIconInfo,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, ICONINFO,
    IsIconic, IsWindowVisible, PW_RENDERFULLCONTENT,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayDesc {
    pub id: u32,
    pub uuid: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct WindowDesc {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub pid: u32,
    pub executable: String,
    pub width: u32,
    pub height: u32,
}

fn stable_display_id(device_name: &str) -> u32 {
    // Stable FNV-1a 32-bit hash (never 0) so display IDs survive restarts.
    let mut h: u32 = 2166136261;
    for b in device_name.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(16777619);
    }
    if h == 0 { 1 } else { h }
}

fn wide_to_string(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

fn monitor_friendly_name(device_name: &[u16]) -> String {
    let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    // SAFETY: `device_name` is null-terminated UTF-16 from MONITORINFOEXW; `dd.cb` is set.
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR(device_name.as_ptr()), 0, &mut dd, 0).as_bool() };
    if ok {
        let s = wide_to_string(&dd.DeviceString).trim().to_string();
        if !s.is_empty() && s != "Generic PnP Monitor" {
            return s;
        }
    }
    let dev = wide_to_string(device_name);
    dev.trim_start_matches("\\\\.\\").to_string()
}

pub fn enumerate_displays() -> Vec<DisplayDesc> {
    let mut out = Vec::<DisplayDesc>::new();
    // SAFETY: `EnumDisplayMonitors` synchronously invokes `monitor_enum_proc` with valid `&mut out`.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(monitor_enum_proc), LPARAM((&raw mut out) as isize));
    }
    out.sort_by_key(|d| (!d.primary, d.x, d.y));
    out
}

unsafe extern "system" fn monitor_enum_proc(hmon: HMONITOR, _hdc: HDC, _rect: *mut RECT, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to `Vec<DisplayDesc>` alive during `EnumDisplayMonitors`.
    unsafe {
        let out = &mut *(lparam.0 as *mut Vec<DisplayDesc>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, (&raw mut info.monitorInfo)).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let w = (r.right - r.left).max(0) as u32;
            let h = (r.bottom - r.top).max(0) as u32;
            if w > 0 && h > 0 {
                let device = wide_to_string(&info.szDevice);
                let id = stable_display_id(&device);
                let primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY
                let name = monitor_friendly_name(&info.szDevice);
                out.push(DisplayDesc {
                    id,
                    uuid: device,
                    name,
                    x: r.left,
                    y: r.top,
                    width: w,
                    height: h,
                    primary,
                });
            }
        }
    }
    BOOL(1)
}

pub fn active_displays() -> Vec<u32> {
    enumerate_displays().into_iter().map(|d| d.id).collect()
}

pub fn display_uuid(id: u32) -> String {
    enumerate_displays().into_iter().find(|d| d.id == id).map(|d| d.uuid).unwrap_or_default()
}

pub fn display_names() -> HashMap<u32, String> {
    enumerate_displays().into_iter().map(|d| (d.id, d.name)).collect()
}

pub fn main_display_id() -> u32 {
    let displays = enumerate_displays();
    displays.iter().find(|d| d.primary).or_else(|| displays.first()).map(|d| d.id).unwrap_or(1)
}

pub fn enumerate_windows() -> Vec<WindowDesc> {
    enumerate_game_windows(false)
}

/// Exclusive applications commonly minimize when the user opens the source picker.
pub fn enumerate_game_windows(include_minimized: bool) -> Vec<WindowDesc> {
    let mut state = (Vec::<WindowDesc>::new(), include_minimized);
    // SAFETY: EnumWindows invokes the callback synchronously with this exact tuple.
    unsafe {
        let _ = EnumWindows(Some(window_enum_proc), LPARAM((&raw mut state) as isize));
    }
    state.0
}

/// Return the output only when the selected foreground client's bounds cover it exactly.
/// This checks geometry, not whether the game's swap chain is exclusive.
pub fn fullscreen_output(id: u32, pid: u32) -> Option<DisplayDesc> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{ClientToScreen, MonitorFromWindow, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow};
    let hwnd = HWND(id as usize as *mut _);
    // SAFETY: All output buffers are stack-owned. An invalid/reused HWND fails closed.
    unsafe {
        if pid == 0 || GetForegroundWindow() != hwnd || window_pid(id) != pid
            || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool()
        {
            return None;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).ok()?;
        if cloaked != 0 { return None; }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut origin = POINT::default();
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool()
            || !GetMonitorInfoW(monitor, &raw mut info.monitorInfo).as_bool()
        {
            return None;
        }
        let r = info.monitorInfo.rcMonitor;
        if origin.x != r.left || origin.y != r.top || client.right != r.right - r.left
            || client.bottom != r.bottom - r.top || client.right <= 0 || client.bottom <= 0
        {
            return None;
        }
        let uuid = wide_to_string(&info.szDevice);
        Some(DisplayDesc {
            id: stable_display_id(&uuid), uuid, name: String::new(), x: r.left, y: r.top,
            width: client.right as u32, height: client.bottom as u32,
            primary: info.monitorInfo.dwFlags & 1 != 0,
        })
    }
}

/// Recheck ownership before binding a WGC session and before publishing its frames.
pub fn window_pid(id: u32) -> u32 {
    let mut pid = 0;
    // SAFETY: the OS validates the handle and writes to the local PID.
    unsafe { GetWindowThreadProcessId(HWND(id as usize as *mut _), Some(&mut pid)); }
    pid
}

fn process_image_path(pid: u32) -> String {
    // SAFETY: Opens a handle with limited query rights, reads image path, and closes the handle.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return String::new();
        }
        String::from_utf16(&buf[..len as usize]).unwrap_or_default()
    }
}

unsafe extern "system" fn window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to the enumeration state alive during `EnumWindows`.
    unsafe {
        let (out, include_minimized) = &mut *(lparam.0 as *mut (Vec<WindowDesc>, bool));
        let minimized = IsIconic(hwnd).as_bool();
        if !IsWindowVisible(hwnd).as_bool() || (minimized && !*include_minimized) {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return BOOL(1);
        }
        let mut title_buf = vec![0u16; (title_len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut title_buf);
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title_buf[..copied as usize]).trim().to_string();
        if title.is_empty() {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(hwnd, &mut rect).is_err()
        {
            return BOOL(1);
        }
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        if !minimized && (w < 120 || h < 80) {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }
        let executable = process_image_path(pid);
        let app = std::path::Path::new(&executable).file_stem()
            .and_then(|s| s.to_str()).unwrap_or("").to_owned();
        let app = if app.is_empty() { title.clone() } else { app };
        out.push(WindowDesc { id: hwnd.0 as usize as u32, title, app, pid, executable, width: w, height: h });
    }
    BOOL(1)
}

struct CachedDib {
    mem_dc: HDC,
    hbmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Drop for CachedDib {
    fn drop(&mut self) {
        // SAFETY: Releases GDI objects created by `CachedDib::ensure`.
        unsafe {
            SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(self.hbmp.into());
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

/// Outcome of a DXGI Desktop Duplication display capture attempt.
pub enum DisplayCapture {
    /// A brand-new desktop frame was acquired from DWM's GPU swapchain.
    Frame(PixelBuffer),
    /// The desktop has not changed since the previous frame (zero CPU work done).
    Unchanged,
    /// DXGI Desktop Duplication is unavailable for this display; fall back to GDI.
    Unavailable,
}

struct DxgiDuplicator {
    device_name: String,
    _device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dupl: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    gpu: Option<(Arc<D3dStudioDevice>, Arc<GpuTexturePool>)>,
    width: u32,
    height: u32,
    has_frame: bool,
    frame_held: bool,
}

enum DxgiOutcome {
    Resident(PixelBuffer),
    Pixels(u32, u32, Vec<u8>),
    Unchanged,
    NotReady,
}

impl Drop for DxgiDuplicator {
    fn drop(&mut self) {
        let _ = self.release_frame();
    }
}

impl DxgiDuplicator {
    fn release_frame(&mut self) -> Result<(), ()> {
        if std::mem::take(&mut self.frame_held) {
            // SAFETY: Each successful acquire is paired with a single release.
            unsafe { self.dupl.ReleaseFrame() }.map_err(|_| ())?;
        }
        Ok(())
    }

    fn open(target_device: &str, prefer_gpu: bool) -> Option<Self> {
        // SAFETY: Enumerates DXGI adapters/outputs and creates a D3D11 device + OutputDuplication on the matching display.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut ai = 0u32;
            while let Ok(adapter1) = factory.EnumAdapters1(ai) {
                ai += 1;
                let mut oi = 0u32;
                while let Ok(output) = adapter1.EnumOutputs(oi) {
                    oi += 1;
                    let Ok(desc) = output.GetDesc() else { continue };
                    let name = wide_to_string(&desc.DeviceName);
                    if !name.eq_ignore_ascii_case(target_device) {
                        continue;
                    }
                    let Ok(output1) = output.cast::<IDXGIOutput1>() else {
                        return None;
                    };
                    let Ok(adapter) = adapter1.cast::<IDXGIAdapter>() else {
                        return None;
                    };
                    // Duplicate directly on the compositor device when the monitor belongs
                    // to it. Hybrid laptops and unsupported drivers keep the dedicated path.
                    let shared = prefer_gpu.then(|| D3dStudioDevice::shared().ok()).flatten()
                        .and_then(|studio| {
                            let luid = adapter1.GetDesc1().ok()?.AdapterLuid;
                            let id = ((luid.HighPart as u64) << 32) | u64::from(luid.LowPart);
                            if studio.adapter_luid() != id { return None; }
                            let dupl = output1.DuplicateOutput(studio.device()).ok()?;
                            Some((studio, dupl))
                        });
                    let (device, ctx, dupl, gpu) = if let Some((studio, dupl)) = shared {
                        log::info!("DXGI GPU-resident fullscreen capture on {}", studio.adapter_name());
                        (studio.device().clone(), studio.context().clone(), dupl,
                         Some((studio, GpuTexturePool::new(2))))
                    } else {
                        let levels = [D3D_FEATURE_LEVEL_11_0];
                        let mut device: Option<ID3D11Device> = None;
                        let mut ctx: Option<ID3D11DeviceContext> = None;
                        if D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            HMODULE::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            Some(&levels),
                            D3D11_SDK_VERSION,
                            Some(&mut device),
                            None,
                            Some(&mut ctx),
                        )
                        .is_err()
                        {
                            return None;
                        }
                        let (Some(device), Some(ctx)) = (device, ctx) else {
                            return None;
                        };
                        let Ok(dupl) = output1.DuplicateOutput(&device) else {
                            return None;
                        };
                        (device, ctx, dupl, None)
                    };
                    let r = desc.DesktopCoordinates;
                    let width = (r.right - r.left).max(1) as u32;
                    let height = (r.bottom - r.top).max(1) as u32;
                    log::info!("DXGI Desktop Duplication active for {name} ({width}x{height})");
                    return Some(Self {
                        device_name: name,
                        _device: device,
                        ctx,
                        dupl,
                        staging: None,
                        gpu,
                        width,
                        height,
                        has_frame: false,
                        frame_held: false,
                    });
                }
            }
            None
        }
    }

    fn capture(&mut self, max_w: u32, max_h: u32, pool: &Arc<BytesPool>) -> Result<DxgiOutcome, ()> {
        // SAFETY: Copy the borrowed frame before ReleaseFrame. Never publish the borrowed resource.
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            // First acquisition waits briefly (25ms) for an initial present; subsequent polls use 0ms timeout.
            let timeout_ms = if self.has_frame { 0 } else { 25 };
            // Keep DXGI from copying intermediate desktop updates between GPU capture ticks.
            self.release_frame()?;
            match self.dupl.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => self.frame_held = true,
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    return Ok(if self.has_frame { DxgiOutcome::Unchanged } else { DxgiOutcome::NotReady });
                }
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => return Err(()),
                Err(_) => return Err(()),
            }

            let out = (|| -> Option<DxgiOutcome> {
                // If LastPresentTime == 0, DWM only updated pointer metadata and did NOT populate desktop pixels!
                // Never read an uninitialized (solid black) texture on frame 0; fall back to GDI until a real present arrives.
                if info.LastPresentTime == 0 {
                    return Some(if self.has_frame { DxgiOutcome::Unchanged } else { DxgiOutcome::NotReady });
                }
                let tex: ID3D11Texture2D = res?.cast().ok()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);
                if desc.Width != self.width || desc.Height != self.height || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                    return None;
                }
                if let Some((studio, pool)) = &self.gpu
                    && let Ok(frame) = pool.acquire_bgra_rt(studio, self.width, self.height)
                {
                    let _guard = studio.lock_context();
                    self.ctx.CopyResource(frame.texture(), &tex);
                    self.has_frame = true;
                    return Some(DxgiOutcome::Resident(PixelBuffer::new_gpu_bgra(frame, true)));
                }
                // No staging allocation or CPU synchronization on the fast path.
                if self.staging.is_none() {
                    let tex_desc = D3D11_TEXTURE2D_DESC {
                        Width: self.width,
                        Height: self.height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    self._device.CreateTexture2D(&tex_desc, None, Some(&mut self.staging)).ok()?;
                }
                let staging = self.staging.as_ref()?;
                let _guard = self.gpu.as_ref().map(|(studio, _)| studio.lock_context());
                self.ctx.CopyResource(staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
                let (w, h) = (self.width as usize, self.height as usize);
                let (dst_w, dst_h) = fit_dimensions(self.width, self.height, max_w.max(64), max_h.max(64));
                let (dw, dh) = (dst_w as usize, dst_h as usize);
                let row_pitch = mapped.RowPitch as usize;
                let base = mapped.pData.cast::<u8>();

                let buf = if !base.is_null() && row_pitch >= w * 4 {
                    let mut pixels = pool.take(dw * dh * 4);
                    if dw == w && dh == h {
                        for y in 0..h {
                            let srow = std::slice::from_raw_parts(base.add(y * row_pitch).cast::<u32>(), w);
                            let drow = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().add(y * w * 4).cast::<u32>(), w);
                            for (d, &s) in drow.iter_mut().zip(srow.iter()) {
                                *d = s | 0xFF00_0000;
                            }
                        }
                    } else {
                        for y in 0..dh {
                            let sy = (y * h / dh).min(h - 1);
                            let srow = std::slice::from_raw_parts(base.add(sy * row_pitch).cast::<u32>(), w);
                            let drow = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().add(y * dw * 4).cast::<u32>(), dw);
                            for (x, d) in drow.iter_mut().enumerate() {
                                let sx = (x * w / dw).min(w - 1);
                                *d = srow[sx] | 0xFF00_0000;
                            }
                        }
                    }
                    self.has_frame = true;
                    Some(DxgiOutcome::Pixels(dst_w, dst_h, pixels))
                } else {
                    None
                };
                self.ctx.Unmap(staging, 0);
                buf
            })();

            if !matches!(&out, Some(DxgiOutcome::Resident(_))) {
                self.release_frame()?;
            }
            out.ok_or(())
        }
    }
}

/// Owned, stack-scoped Windows display capturer (DXGI Desktop Duplication with automatic GDI fallback).
///
/// IMPORTANT: Never store D3D11 / DXGI COM objects in a `thread_local!`: Windows runs `thread_local!`
/// destructors inside `FlsCallback`/`DllMain` under the OS Loader Lock, which deadlocks D3D11/DXGI driver
/// teardown when a capture thread exits (FPS change, scene switch, or app close). Owning `DisplayCapturer`
/// as a regular local variable on the capture thread guarantees clean COM release before thread exit.
pub struct DisplayCapturer {
    dxgi: Option<DxgiDuplicator>,
    dxgi_retry_at: Option<Instant>,
    dib: Option<CachedDib>,
    cursor_dib: Option<CachedDib>,
    last_desktop: Option<(u32, u32, Vec<u8>)>,
    last_cursor: Option<(i32, i32, isize)>,
    last_target: Option<(String, u32, u32)>,
    bytes_pool: Arc<BytesPool>,
}

impl Default for DisplayCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplayCapturer {
    pub fn new() -> Self {
        Self {
            dxgi: None,
            dxgi_retry_at: None,
            dib: None,
            cursor_dib: None,
            last_desktop: None,
            last_cursor: None,
            last_target: None,
            bytes_pool: BytesPool::new(4),
        }
    }

    /// Captures a frame via DXGI Desktop Duplication when available, automatically seeding or
    /// falling back to GDI whenever DXGI has not presented yet or access is transiently lost.
    pub fn capture(&mut self, display: &DisplayDesc, cursor: bool, max_w: u32, max_h: u32) -> DisplayCapture {
        self.capture_output(display, cursor, max_w, max_h, true)
    }

    /// Fullscreen games must never drop through to BitBlt during a mode switch.
    pub fn capture_game(&mut self, display: &DisplayDesc, cursor: bool, max_w: u32, max_h: u32) -> DisplayCapture {
        self.capture_output(display, cursor, max_w, max_h, false)
    }

    fn capture_output(&mut self, display: &DisplayDesc, cursor: bool, max_w: u32, max_h: u32, allow_gdi: bool) -> DisplayCapture {
        let (want_w, want_h) = fit_dimensions(display.width.max(2), display.height.max(2), max_w.max(64), max_h.max(64));
        let target_sig = (display.uuid.clone(), want_w, want_h);
        if self.last_target.as_ref() != Some(&target_sig) {
            self.last_target = Some(target_sig);
            self.last_desktop = None;
            self.last_cursor = None;
            // Force a fresh frame when display target or output dimensions change (e.g. 1080p <-> 720p).
            if let Some(dxgi) = self.dxgi.as_mut() {
                dxgi.has_frame = false;
            }
        }

        let try_dxgi = self.dxgi_retry_at.is_none_or(|at| Instant::now() >= at);
        if try_dxgi {
            let prefer_gpu = !allow_gdi && !cursor && (want_w, want_h) == (display.width, display.height)
                && gpu_acceleration_enabled();
            let needs_open = self.dxgi.as_ref().is_none_or(|d| {
                (!prefer_gpu && d.gpu.is_some()) || !d.device_name.eq_ignore_ascii_case(&display.uuid)
                    || d.width != display.width
                    || d.height != display.height
            });
            if needs_open {
                self.dxgi = None;
                self.dxgi = DxgiDuplicator::open(&display.uuid, prefer_gpu);
                if self.dxgi.is_none() {
                    log::warn!("DXGI Desktop Duplication unavailable for {}", display.uuid);
                    self.dxgi_retry_at = Some(Instant::now() + Duration::from_millis(if allow_gdi { 5000 } else { 500 }));
                } else {
                    self.dxgi_retry_at = None;
                }
            }
            if let Some(dxgi) = self.dxgi.as_mut() {
                match dxgi.capture(max_w, max_h, &self.bytes_pool) {
                    Ok(DxgiOutcome::Resident(frame)) => return DisplayCapture::Frame(frame),
                    Ok(DxgiOutcome::Pixels(dw, dh, mut pixels)) => {
                        if cursor {
                            let cur = current_cursor_state(display);
                            self.last_cursor = cur;
                            // Reuse the clean-desktop buffer in place (no per-frame 8.3 MB VirtualAlloc).
                            match &mut self.last_desktop {
                                Some((lw, lh, buf)) if *lw == dw && *lh == dh && buf.len() == pixels.len() => {
                                    buf.copy_from_slice(&pixels);
                                }
                                slot => {
                                    *slot = Some((dw, dh, pixels.clone()));
                                }
                            }
                            if cur.is_some() {
                                overlay_cursor_on_bgra(
                                    &mut self.cursor_dib,
                                    &mut pixels,
                                    dw as i32,
                                    dh as i32,
                                    display,
                                );
                            }
                        } else {
                            self.last_desktop = None;
                            self.last_cursor = None;
                        }
                        if let Some(buf) = PixelBuffer::new_bgra_pooled(
                            dw as usize,
                            dh as usize,
                            pixels,
                            true,
                            Arc::clone(&self.bytes_pool),
                        ) {
                            return DisplayCapture::Frame(buf);
                        }
                    }
                    Ok(DxgiOutcome::Unchanged) => {
                        if cursor
                            && let Some((dw, dh, clean)) = &self.last_desktop
                            && *dw == want_w
                            && *dh == want_h
                        {
                            let cur = current_cursor_state(display);
                            if cur != self.last_cursor {
                                self.last_cursor = cur;
                                let mut pixels = self.bytes_pool.take(clean.len());
                                pixels.copy_from_slice(clean);
                                if cur.is_some() {
                                    overlay_cursor_on_bgra(
                                        &mut self.cursor_dib,
                                        &mut pixels,
                                        *dw as i32,
                                        *dh as i32,
                                        display,
                                    );
                                }
                                if let Some(buf) = PixelBuffer::new_bgra_pooled(
                                    *dw as usize,
                                    *dh as usize,
                                    pixels,
                                    true,
                                    Arc::clone(&self.bytes_pool),
                                ) {
                                    return DisplayCapture::Frame(buf);
                                }
                            }
                        }
                        return DisplayCapture::Unchanged;
                    }
                    Ok(DxgiOutcome::NotReady) => {
                        // Fall through to one-shot GDI below so the preview is immediately visible (never black).
                    }
                    Err(()) => {
                        // Access lost (mode switch / fullscreen game / UAC): drop cleanly and fall back to GDI.
                        self.dxgi = None;
                        self.last_desktop = None;
                        self.last_cursor = None;
                        self.dxgi_retry_at = Some(Instant::now() + Duration::from_secs(1));
                    }
                }
            }
        }

        if !allow_gdi { return DisplayCapture::Unavailable; }
        match capture_display_with_dib(&mut self.dib, display, cursor, max_w, max_h, Some(&self.bytes_pool)) {
            Some(f) => DisplayCapture::Frame(f),
            None => DisplayCapture::Unavailable,
        }
    }
}

/// Captures a Windows display region as a top-down 32-bit BGRA `PixelBuffer`.
pub fn capture_display(display: &DisplayDesc, cursor: bool, max_w: u32, max_h: u32) -> Option<PixelBuffer> {
    let mut dib = None;
    capture_display_with_dib(&mut dib, display, cursor, max_w, max_h, None)
}

fn ensure_cached_dib(slot: &mut Option<CachedDib>, screen_dc: HDC, dw: i32, dh: i32) -> Option<&CachedDib> {
    let needs_new = slot.as_ref().is_none_or(|c| c.w != dw || c.h != dh);
    if needs_new {
        *slot = None;
        // SAFETY: Standard Win32 compatible DC + top-down 32-bit DIBSection; freed on `CachedDib::drop`.
        unsafe {
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: dw,
                    biHeight: -dh, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let old = SelectObject(mem_dc, hbmp.into());
            *slot = Some(CachedDib { mem_dc, hbmp, old, bits: bits.cast::<u8>(), w: dw, h: dh });
        }
    }
    slot.as_ref()
}

fn capture_display_with_dib(
    slot: &mut Option<CachedDib>,
    display: &DisplayDesc,
    cursor: bool,
    max_w: u32,
    max_h: u32,
    pool: Option<&Arc<BytesPool>>,
) -> Option<PixelBuffer> {
    let src_w = display.width as i32;
    let src_h = display.height as i32;
    if src_w <= 0 || src_h <= 0 {
        return None;
    }
    let (dst_w, dst_h) = fit_dimensions(display.width, display.height, max_w.max(64), max_h.max(64));
    let (dw, dh) = (dst_w as i32, dst_h as i32);

    // SAFETY: Standard GDI DIBSection + BitBlt/StretchBlt; screen DC is released before return.
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let Some(cache) = ensure_cached_dib(slot, screen_dc, dw, dh) else {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        };
        let ok = if dw == src_w && dh == src_h {
            BitBlt(cache.mem_dc, 0, 0, dw, dh, Some(screen_dc), display.x, display.y, SRCCOPY).is_ok()
        } else {
            SetStretchBltMode(cache.mem_dc, HALFTONE);
            StretchBlt(cache.mem_dc, 0, 0, dw, dh, Some(screen_dc), display.x, display.y, src_w, src_h, SRCCOPY).as_bool()
        };

        if ok && cursor {
            draw_cursor_on_dc(cache.mem_dc, display.x, display.y, src_w, src_h, dw, dh);
        }

        let buf = if ok {
            let px_count = (dst_w as usize) * (dst_h as usize);
            let len = px_count * 4;
            let mut pixels = match pool {
                Some(p) => p.take(len),
                None => vec![0u8; len],
            };
            // Copy and force opaque alpha (0xFF00_0000) in u32 words (auto-vectorizes to AVX2).
            let src_u32 = std::slice::from_raw_parts(cache.bits.cast::<u32>(), px_count);
            let dst_u32 = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u32>(), px_count);
            for (d, &s) in dst_u32.iter_mut().zip(src_u32.iter()) {
                *d = s | 0xFF00_0000;
            }
            match pool {
                Some(p) => PixelBuffer::new_bgra_pooled(dst_w as usize, dst_h as usize, pixels, true, Arc::clone(p)),
                None => PixelBuffer::new_bgra_opaque(dst_w as usize, dst_h as usize, pixels),
            }
        } else {
            None
        };

        let _ = ReleaseDC(None, screen_dc);
        buf
    }
}

/// Returns `(rel_x, rel_y, hcursor)` when the OS cursor is currently visible within `display`.
fn current_cursor_state(display: &DisplayDesc) -> Option<(i32, i32, isize)> {
    // SAFETY: Standard Win32 `GetCursorInfo` query.
    unsafe {
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags != CURSOR_SHOWING || ci.hCursor.is_invalid() {
            return None;
        }
        let rx = ci.ptScreenPos.x - display.x;
        let ry = ci.ptScreenPos.y - display.y;
        let sw = display.width as i32;
        let sh = display.height as i32;
        if rx < -64 || ry < -64 || rx > sw + 64 || ry > sh + 64 {
            return None;
        }
        Some((rx, ry, ci.hCursor.0 as isize))
    }
}

/// Composites the live Windows cursor onto a BGRA buffer using a small reusable 64x64 patch DIB
/// so alpha, monochrome, and XOR (I-beam) cursors render accurately in < 20 microseconds.
fn overlay_cursor_on_bgra(
    patch_dib: &mut Option<CachedDib>,
    pixels: &mut [u8],
    dst_w: i32,
    dst_h: i32,
    display: &DisplayDesc,
) {
    const PATCH: i32 = 64;
    let src_w = display.width as i32;
    let src_h = display.height as i32;
    if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
        return;
    }
    // SAFETY: Copies a small clamped patch from `pixels`, invokes `DrawIconEx`, and copies it back.
    unsafe {
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags != CURSOR_SHOWING || ci.hCursor.is_invalid() {
            return;
        }
        let rx = ci.ptScreenPos.x - display.x;
        let ry = ci.ptScreenPos.y - display.y;
        if rx < -PATCH || ry < -PATCH || rx > src_w + PATCH || ry > src_h + PATCH {
            return;
        }
        let mut hx = 0i32;
        let mut hy = 0i32;
        let mut ii = ICONINFO::default();
        if GetIconInfo(ci.hCursor.into(), &mut ii).is_ok() {
            hx = ii.xHotspot as i32;
            hy = ii.yHotspot as i32;
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor.into());
            }
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask.into());
            }
        }
        let cx = ((rx - hx) as i64 * dst_w as i64 / src_w.max(1) as i64) as i32;
        let cy = ((ry - hy) as i64 * dst_h as i64 / src_h.max(1) as i64) as i32;
        let x0 = cx.max(0);
        let y0 = cy.max(0);
        let x1 = (cx + PATCH).min(dst_w);
        let y1 = (cy + PATCH).min(dst_h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }
        let Some(cache) = ensure_cached_dib(patch_dib, screen_dc, PATCH, PATCH) else {
            let _ = ReleaseDC(None, screen_dc);
            return;
        };
        let _ = ReleaseDC(None, screen_dc);

        let pw = (x1 - x0) as usize;
        let dw = dst_w as usize;
        let patch_stride = (PATCH as usize) * 4;
        // Copy background patch into DIB at offset (x0 - cx, y0 - cy).
        let ox = (x0 - cx) as usize;
        let oy = (y0 - cy) as usize;
        for row in 0..(y1 - y0) as usize {
            let src_off = ((y0 as usize + row) * dw + x0 as usize) * 4;
            let dst_off = (oy + row) * patch_stride + ox * 4;
            std::ptr::copy_nonoverlapping(pixels.as_ptr().add(src_off), cache.bits.add(dst_off), pw * 4);
        }
        let _ = DrawIconEx(cache.mem_dc, 0, 0, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
        // Copy composited patch back and keep alpha opaque.
        for row in 0..(y1 - y0) as usize {
            let dst_off = ((y0 as usize + row) * dw + x0 as usize) * 4;
            let src_off = (oy + row) * patch_stride + ox * 4;
            let srow = std::slice::from_raw_parts(cache.bits.add(src_off).cast::<u32>(), pw);
            let drow = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().add(dst_off).cast::<u32>(), pw);
            for (d, &s) in drow.iter_mut().zip(srow.iter()) {
                *d = s | 0xFF00_0000;
            }
        }
    }
}

unsafe fn draw_cursor_on_dc(dc: HDC, ox: i32, oy: i32, src_w: i32, src_h: i32, dst_w: i32, dst_h: i32) {
    // SAFETY: Caller passes a valid memory DC; icon bitmaps returned by GetIconInfo are deleted.
    unsafe {
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags != CURSOR_SHOWING || ci.hCursor.is_invalid() {
            return;
        }
        let rx = ci.ptScreenPos.x - ox;
        let ry = ci.ptScreenPos.y - oy;
        if rx < -32 || ry < -32 || rx > src_w + 32 || ry > src_h + 32 {
            return;
        }
        let mut hx = 0i32;
        let mut hy = 0i32;
        let mut ii = ICONINFO::default();
        if GetIconInfo(ci.hCursor.into(), &mut ii).is_ok() {
            hx = ii.xHotspot as i32;
            hy = ii.yHotspot as i32;
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor.into());
            }
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask.into());
            }
        }
        let x = ((rx - hx) as i64 * dst_w as i64 / src_w.max(1) as i64) as i32;
        let y = ((ry - hy) as i64 * dst_h as i64 / src_h.max(1) as i64) as i32;
        let _ = DrawIconEx(dc, x, y, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
    }
}

/// Captures a specific top-level window using `PrintWindow(PW_RENDERFULLCONTENT)`.
pub fn capture_window(hwnd_u32: u32) -> Option<PixelBuffer> {
    let hwnd = HWND(hwnd_u32 as usize as *mut c_void);
    // SAFETY: Standard Win32 window capture via PrintWindow into a DIBSection.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        let w = (rect.right - rect.left).max(0);
        let h = (rect.bottom - rect.top).max(0);
        if w < 2 || h < 2 || w > 8192 || h > 8192 {
            return None;
        }
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        };
        let old = SelectObject(mem_dc, hbmp.into());
        let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool()
            || PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut buf = None;
        if ok && !bits.is_null() {
            let len = (w as usize) * (h as usize) * 4;
            let mut pixels = vec![0u8; len];
            std::ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), len);
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
            buf = PixelBuffer::new_bgra(w as usize, h as usize, pixels);
        }
        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        buf
    }
}

fn fit_dimensions(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w.max(2), h.max(2));
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let nw = ((w as f64 * scale).round() as u32).max(2) & !1;
    let nh = ((h as f64 * scale).round() as u32).max(2) & !1;
    (nw.max(2), nh.max(2))
}

/// Renders UTF-8 text into a transparent BGRA `PixelBuffer` using Windows GDI ClearType
/// (white-on-black mask pass to recover clean alpha, then tinted to `rgb`).
pub fn render_text_bgra(
    text: &str,
    font_family: &str,
    px_size: f32,
    bold: bool,
    rgb: u32,
    max_width: Option<u32>,
) -> Option<PixelBuffer> {
    if text.is_empty() {
        return None;
    }
    let height_px = -(px_size.clamp(8.0, 512.0).round() as i32);
    let weight = if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 };
    let face: Vec<u16> = font_family.encode_utf16().chain(std::iter::once(0)).collect();
    let mut wide_text: Vec<u16> = text.encode_utf16().collect();
    if wide_text.is_empty() {
        return None;
    }

    // SAFETY: Standard GDI font + DIBSection rendering; all GDI handles cleaned up before return.
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let _ = ReleaseDC(None, screen_dc);
        if mem_dc.is_invalid() {
            return None;
        }
        let hfont = CreateFontW(
            height_px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(0),
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let old_font = SelectObject(mem_dc, hfont.into());

        let mut flags = DT_LEFT | DT_NOPREFIX;
        let mut rect = RECT { left: 0, top: 0, right: max_width.unwrap_or(4096) as i32, bottom: 0 };
        if max_width.is_some() {
            flags |= DT_WORDBREAK;
        }
        DrawTextW(mem_dc, &mut wide_text, &mut rect, flags | DT_CALCRECT);
        let pad = (px_size * 0.15).ceil() as i32;
        let w = (rect.right - rect.left + pad * 2).clamp(2, 4096);
        let h = (rect.bottom - rect.top + pad * 2).clamp(2, 4096);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            SelectObject(mem_dc, old_font);
            let _ = DeleteObject(hfont.into());
            let _ = DeleteDC(mem_dc);
            return None;
        };
        let old_bmp = SelectObject(mem_dc, hbmp.into());

        // Clear to black, render white text so brightness = alpha coverage.
        let len = (w as usize) * (h as usize) * 4;
        std::ptr::write_bytes(bits.cast::<u8>(), 0, len);
        SetBkMode(mem_dc, TRANSPARENT);
        SetBkColor(mem_dc, windows::Win32::Foundation::COLORREF(0));
        SetTextColor(mem_dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut draw_rect = RECT { left: pad, top: pad, right: w - pad, bottom: h - pad };
        DrawTextW(mem_dc, &mut wide_text, &mut draw_rect, flags);

        let mut pixels = vec![0u8; len];
        std::ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), len);

        let tr = ((rgb >> 16) & 0xFF) as u8;
        let tg = ((rgb >> 8) & 0xFF) as u8;
        let tb = (rgb & 0xFF) as u8;
        for px in pixels.chunks_exact_mut(4) {
            let alpha = ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8;
            px[0] = tb;
            px[1] = tg;
            px[2] = tr;
            px[3] = alpha;
        }

        SelectObject(mem_dc, old_bmp);
        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteObject(hfont.into());
        let _ = DeleteDC(mem_dc);
        PixelBuffer::new_bgra(w as usize, h as usize, pixels)
    }
}

pub fn measure_text(
    text: &str,
    font_family: &str,
    px_size: f32,
    bold: bool,
    max_width: Option<u32>,
) -> Option<(f32, f32)> {
    let buf = render_text_bgra(text, font_family, px_size, bold, 0xFFFFFF, max_width)?;
    Some((buf.width() as f32, buf.height() as f32))
}
