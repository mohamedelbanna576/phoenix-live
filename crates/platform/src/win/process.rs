//! Process, thread QoS, power management, and system info on Windows.

use windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_HIGHEST,
};
use windows::core::{PCWSTR, w};

pub fn spawn_detached(name: &str, work: impl FnOnce() + Send + 'static) {
    let clean: String = name.chars().filter(|&c| c != '\0').collect();
    if let Err(e) = std::thread::Builder::new().name(clean).spawn(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    }) {
        log::error!("Could not spawn detached thread {name}: {e}");
    }
}

pub fn cpu_time_secs() -> f64 {
    let mut create = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle; output pointers are valid locals.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut create, &mut exit, &mut kernel, &mut user).is_ok() };
    if !ok {
        return 0.0;
    }
    let to_secs = |ft: FILETIME| {
        let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        ticks as f64 / 10_000_000.0
    };
    to_secs(kernel) + to_secs(user)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadQos {
    UserInteractive,
    UserInitiated,
    Utility,
}

pub fn set_thread_qos(qos: ThreadQos) -> bool {
    let prio = match qos {
        ThreadQos::UserInteractive => THREAD_PRIORITY_HIGHEST,
        ThreadQos::UserInitiated => THREAD_PRIORITY_ABOVE_NORMAL,
        ThreadQos::Utility => THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: GetCurrentThread returns the current thread pseudo-handle; SetThreadPriority takes no pointers.
    unsafe { SetThreadPriority(GetCurrentThread(), prio).is_ok() }
}

pub fn phys_footprint() -> Option<u64> {
    let mut pmc = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle; `pmc.cb` matches exact struct size.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).is_ok() };
    ok.then_some(pmc.WorkingSetSize as u64)
}

fn reg_string(subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut bytes = 0u32;
    // SAFETY: Registry query with valid static UTF-16 key/value names; first call gets buffer size.
    let err = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, subkey, value, RRF_RT_REG_SZ, None, None, Some(&mut bytes)) };
    if err.is_err() || bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: `buf` has at least `bytes` writable bytes.
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if err.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]).trim().to_string())
}

pub fn os_version_string() -> String {
    let build = reg_string(w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"))
        .unwrap_or_default();
    let display = reg_string(w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("DisplayVersion"))
        .unwrap_or_default();
    let major = if build.parse::<u32>().unwrap_or(0) >= 22000 { "11" } else { "10" };
    if !display.is_empty() && !build.is_empty() {
        format!("{major} {display} (build {build})")
    } else if !build.is_empty() {
        format!("{major} (build {build})")
    } else {
        major.into()
    }
}

pub fn cpu_brand_string() -> String {
    reg_string(w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), w!("ProcessorNameString"))
        .unwrap_or_else(|| "x86_64 CPU".into())
}

pub fn total_memory_bytes() -> u64 {
    let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `mem.dwLength` is initialized to the exact struct size.
    if unsafe { GlobalMemoryStatusEx(&mut mem).is_ok() } { mem.ullTotalPhys } else { 0 }
}

pub fn sysctl_string(name: &str) -> Option<String> {
    match name {
        "kern.osproductversion" => Some(os_version_string()),
        "machdep.cpu.brand_string" => Some(cpu_brand_string()),
        _ => None,
    }
}

pub fn sysctl_u64(name: &str) -> Option<u64> {
    match name {
        "hw.memsize" => Some(total_memory_bytes()),
        "hw.ncpu" | "hw.logicalcpu" => std::thread::available_parallelism().ok().map(|n| n.get() as u64),
        _ => None,
    }
}

pub fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess/GetExitCodeProcess/CloseHandle operate on a freshly acquired handle.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        ok && code == STILL_ACTIVE.0 as u32
    }
}
