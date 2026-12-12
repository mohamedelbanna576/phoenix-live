//! Global extra mouse button capture on Windows via `WH_MOUSE_LL`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, MSG, MSLLHOOKSTRUCT, SetWindowsHookExW,
    TranslateMessage, WH_MOUSE_LL, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

pub const FIRST_EXTRA_BUTTON: i64 = 2;

pub struct MouseButtonHook {
    buttons: Arc<AtomicU64>,
    learning: Arc<AtomicBool>,
}

struct HookState {
    buttons: Arc<AtomicU64>,
    learning: Arc<AtomicBool>,
    on_press: parking_lot::Mutex<Box<dyn Fn(i64) + Send + 'static>>,
}

static STATE: OnceLock<HookState> = OnceLock::new();

impl MouseButtonHook {
    pub fn start(on_press: impl Fn(i64) + Send + 'static) -> Self {
        let mut started = false;
        let state = STATE.get_or_init(|| {
            started = true;
            HookState {
                buttons: Arc::new(AtomicU64::new(0)),
                learning: Arc::new(AtomicBool::new(false)),
                on_press: parking_lot::Mutex::new(Box::new(|_| {})),
            }
        });
        *state.on_press.lock() = Box::new(on_press);
        state.buttons.store(0, Ordering::Relaxed);
        state.learning.store(false, Ordering::Relaxed);
        if started {
            let _ = std::thread::Builder::new().name("phoenix-live-mouse".into()).spawn(|| {
                // SAFETY: Installs a standard low-level mouse hook and pumps messages on this thread.
                unsafe {
                    if SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), None, 0).is_ok() {
                        let mut msg = MSG::default();
                        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
            });
        }
        Self { buttons: state.buttons.clone(), learning: state.learning.clone() }
    }

    pub fn set_buttons(&self, buttons: impl IntoIterator<Item = i64>) {
        let mask = buttons
            .into_iter()
            .filter(|b| (FIRST_EXTRA_BUTTON..64).contains(b))
            .fold(0u64, |mask, b| mask | (1u64 << b));
        self.buttons.store(mask, Ordering::Relaxed);
    }

    pub fn set_learning(&self, on: bool) {
        self.learning.store(on, Ordering::Relaxed);
    }
}

impl Drop for MouseButtonHook {
    fn drop(&mut self) {
        self.buttons.store(0, Ordering::Relaxed);
        self.learning.store(false, Ordering::Relaxed);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: Standard WH_MOUSE_LL callback; `lparam` points to `MSLLHOOKSTRUCT` when `code >= 0`.
    unsafe {
        if code >= 0 && let Some(state) = STATE.get() {
            let msg = wparam.0 as u32;
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let button = match msg {
                WM_MBUTTONDOWN | WM_MBUTTONUP => Some((2i64, msg == WM_MBUTTONDOWN)),
                WM_XBUTTONDOWN | WM_XBUTTONUP => {
                    let xbtn = ((info.mouseData >> 16) & 0xFFFF) as i64;
                    Some((2 + xbtn, msg == WM_XBUTTONDOWN))
                }
                _ => None,
            };
            if let Some((btn, down)) = button {
                let learning = state.learning.load(Ordering::Relaxed);
                let captured = (FIRST_EXTRA_BUTTON..64).contains(&btn)
                    && (learning || (state.buttons.load(Ordering::Relaxed) & (1u64 << btn)) != 0);
                if captured {
                    if down {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            (state.on_press.lock())(btn);
                        }));
                    }
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

pub fn has_permission() -> bool {
    true
}

pub const PERMISSION_SETTINGS_URL: &str = "";

pub fn request_permission() {}
