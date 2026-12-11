//! Windows filesystem helpers (free disk space, writability, safe replace).

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::PCWSTR;

pub fn available_disk_bytes(dir: &Path) -> Option<u64> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free_avail = 0u64;
    // SAFETY: `wide` is null-terminated UTF-16 and `free_avail` is a valid local u64.
    let ok = unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_avail), None, None).is_ok() };
    ok.then_some(free_avail)
}

pub fn is_writable(path: &Path) -> bool {
    if path.is_dir() {
        let probe = path.join(format!(".phoenix-live-write-probe-{}", std::process::id()));
        if std::fs::OpenOptions::new().create_new(true).write(true).open(&probe).is_ok() {
            let _ = std::fs::remove_file(&probe);
            return true;
        }
        return false;
    }
    std::fs::OpenOptions::new().append(true).open(path).is_ok()
}

pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let backup = b.with_extension("old");
    let _ = std::fs::remove_file(&backup);
    if b.exists() {
        std::fs::rename(b, &backup)?;
    }
    if let Err(err) = std::fs::rename(a, b) {
        let _ = std::fs::rename(&backup, b);
        return Err(err);
    }
    let _ = std::fs::remove_file(&backup);
    Ok(())
}
