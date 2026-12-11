//! User locale detection on Windows.

use windows::Win32::Globalization::GetUserDefaultLocaleName;

/// Returns the current Windows user locale name (e.g. `"en-US"`, `"es-ES"`).
pub fn user_locale() -> Option<String> {
    let mut buf = [0u16; 85];
    // SAFETY: `buf` is a valid writable UTF-16 buffer of length LOCALE_NAME_MAX_LENGTH (85).
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if len <= 1 {
        return None;
    }
    let end = (len as usize).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}
