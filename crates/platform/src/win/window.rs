//! Applies the embedded Phoenix Live `.ico` resource to the app's Win32 windows
//! so the icon appears in the Windows taskbar, title bar, and Alt+Tab switcher.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowThreadProcessId, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW,
    WM_SETICON,
};
use windows::core::{BOOL, PCWSTR};

struct IconHandles {
    pid: u32,
    big: isize,
    small: isize,
}

/// Loads icon resource #1 (`resources/AppIcon.ico`) from the executable and sets it
/// as both `ICON_BIG` and `ICON_SMALL` on all top-level windows of this process.
pub fn apply_app_icon() {
    // SAFETY: Win32 module, icon loading, and window enumeration operate on our own process handles.
    unsafe {
        let Ok(hinstance) = GetModuleHandleW(None) else { return };
        let res_id = PCWSTR(1usize as *const u16);
        let big = LoadImageW(
            Some(hinstance.into()),
            res_id,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_DEFAULTCOLOR,
        )
        .map(|h| h.0 as isize)
        .unwrap_or(0);
        let small = LoadImageW(
            Some(hinstance.into()),
            res_id,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .map(|h| h.0 as isize)
        .unwrap_or(0);
        if big == 0 && small == 0 {
            return;
        }
        let mut ctx = IconHandles { pid: GetCurrentProcessId(), big, small };
        let _ = EnumWindows(Some(enum_proc), LPARAM((&raw mut ctx) as isize));
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to `IconHandles` alive for the entire `EnumWindows` call.
    unsafe {
        let ctx = &*(lparam.0 as *const IconHandles);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.pid {
            if ctx.big != 0 {
                let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(ctx.big)));
            }
            if ctx.small != 0 {
                let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(ctx.small)));
            }
        }
    }
    BOOL(1)
}
