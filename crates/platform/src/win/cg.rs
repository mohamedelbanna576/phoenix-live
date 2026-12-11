//! Windows displays, windows, GDI screen/window capture, and text rasterization.

use super::cv::PixelBuffer;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DISPLAY_DEVICEW, DT_CALCRECT,
    DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EnumDisplayDevicesW,
    EnumDisplayMonitors, FF_DONTCARE, FONT_CHARSET, FW_BOLD, FW_NORMAL, GetDC, GetMonitorInfoW,
    HALFTONE, HDC, HMONITOR, MONITORINFOEXW, OUT_TT_PRECIS, ReleaseDC, SRCCOPY, SelectObject,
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
use windows::core::{BOOL, PCWSTR, PWSTR};

#[derive(Clone, Debug)]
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
    let mut out = Vec::<WindowDesc>::new();
    // SAFETY: `EnumWindows` synchronously invokes `window_enum_proc` with valid `&mut out`.
    unsafe {
        let _ = EnumWindows(Some(window_enum_proc), LPARAM((&raw mut out) as isize));
    }
    out
}

fn process_exe_name(pid: u32) -> String {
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
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    }
}

unsafe extern "system" fn window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to `Vec<WindowDesc>` alive during `EnumWindows`.
    unsafe {
        let out = &mut *(lparam.0 as *mut Vec<WindowDesc>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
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
        if w < 120 || h < 80 {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }
        let app = process_exe_name(pid);
        let app = if app.is_empty() { title.clone() } else { app };
        out.push(WindowDesc { id: hwnd.0 as usize as u32, title, app, pid, width: w, height: h });
    }
    BOOL(1)
}

/// Captures a Windows display region as a top-down 32-bit BGRA `PixelBuffer` (optionally scaling down).
pub fn capture_display(display: &DisplayDesc, cursor: bool, max_w: u32, max_h: u32) -> Option<PixelBuffer> {
    let src_w = display.width as i32;
    let src_h = display.height as i32;
    if src_w <= 0 || src_h <= 0 {
        return None;
    }
    let (dst_w, dst_h) = fit_dimensions(display.width, display.height, max_w.max(64), max_h.max(64));
    let (dw, dh) = (dst_w as i32, dst_h as i32);

    // SAFETY: Standard GDI DIBSection + BitBlt/StretchBlt; every GDI resource is released before return.
    unsafe {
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
            let _ = ReleaseDC(None, screen_dc);
            return None;
        };
        let old = SelectObject(mem_dc, hbmp.into());
        let ok = if dw == src_w && dh == src_h {
            BitBlt(mem_dc, 0, 0, dw, dh, Some(screen_dc), display.x, display.y, SRCCOPY).is_ok()
        } else {
            SetStretchBltMode(mem_dc, HALFTONE);
            StretchBlt(mem_dc, 0, 0, dw, dh, Some(screen_dc), display.x, display.y, src_w, src_h, SRCCOPY).as_bool()
        };

        if ok && cursor {
            draw_cursor_on_dc(mem_dc, display.x, display.y, src_w, src_h, dw, dh);
        }

        let mut buf = None;
        if ok && !bits.is_null() {
            let len = (dst_w as usize) * (dst_h as usize) * 4;
            let mut pixels = vec![0u8; len];
            std::ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), len);
            // GDI BitBlt leaves alpha channel 0: force opaque 255.
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
            buf = PixelBuffer::new_bgra(dst_w as usize, dst_h as usize, pixels);
        }

        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        buf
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
