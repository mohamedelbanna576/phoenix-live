//! Windows GPU adapter detection, DXGI VRAM usage, and PDH engine utilization telemetry.
//!
//! Reads per-adapter 3D, Video Encode, and Video Decode utilization from Windows Performance
//! Data Helper (`\GPU Engine(*)\Utilization Percentage`), matching Windows Task Manager's
//! GPU utilization calculation, alongside `IDXGIAdapter3::QueryVideoMemoryInfo` for live
//! dedicated VRAM and shared GPU memory usage.

use std::collections::HashMap;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{Interface, PCWSTR, w};

/// Returns the primary DXGI GPU adapter's display name (e.g. "NVIDIA GeForce RTX 4060 Laptop GPU").
pub fn primary_adapter_name() -> Option<String> {
    // SAFETY: Standard DXGI COM factory & adapter enumeration.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = factory.EnumAdapters1(0).ok()?;
        let desc = adapter.GetDesc1().ok()?;
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len]).trim().to_string();
        (!name.is_empty()).then_some(name)
    }
}

/// Snapshot of live GPU engine utilization and video memory usage for an adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuTelemetry {
    /// Overall GPU utilization (%), computed as the maximum across engine groups on the adapter
    /// (matching Windows Task Manager's GPU tab).
    pub utilization: Option<f32>,
    /// 3D engine utilization (%).
    pub engine_3d: Option<f32>,
    /// Hardware video encoder engine utilization (%).
    pub engine_encode: Option<f32>,
    /// Hardware video decoder engine utilization (%).
    pub engine_decode: Option<f32>,
    /// Process / adapter dedicated VRAM usage (MiB).
    pub vram_used_mb: Option<f32>,
    /// Available dedicated VRAM budget (MiB).
    pub vram_budget_mb: Option<f32>,
    /// Shared system GPU memory usage (MiB).
    pub shared_mem_used_mb: Option<f32>,
}

/// Low-overhead PDH + DXGI GPU monitor. Sample at ~1 Hz.
pub struct GpuMonitor {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    primed: bool,
    scratch: Vec<u8>,
}

// SAFETY: Access to `GpuMonitor` is serialized by `Mutex<GpuSampler>`. PDH handles are
// process-scoped opaque handles safe to query from any thread under external synchronization.
unsafe impl Send for GpuMonitor {}

impl Drop for GpuMonitor {
    fn drop(&mut self) {
        if !self.query.is_invalid() {
            // SAFETY: Releases the PDH query opened in `GpuMonitor::new`.
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }
}

impl GpuMonitor {
    /// Opens a PDH query for `\GPU Engine(*)\Utilization Percentage` and takes the initial
    /// baseline sample. Always succeeds even if PDH counters are unavailable (DXGI VRAM queries
    /// continue to work).
    pub fn new() -> Self {
        let mut query = PDH_HQUERY::default();
        let mut counter = PDH_HCOUNTER::default();
        let mut primed = false;
        // SAFETY: Standard PDH query lifecycle with static UTF-16 English counter path.
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) == 0 {
                let path = w!(r"\GPU Engine(*)\Utilization Percentage");
                if PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0 {
                    primed = PdhCollectQueryData(query) == 0;
                } else {
                    let _ = PdhCloseQuery(query);
                    query = PDH_HQUERY::default();
                }
            }
        }
        Self { query, counter, primed, scratch: Vec::new() }
    }

    /// Samples GPU engine utilization and DXGI video memory for `target_luid` (or the primary
    /// adapter if `None` or `0`).
    pub fn sample(&mut self, target_luid: Option<u64>) -> GpuTelemetry {
        let luid = target_luid.filter(|&v| v != 0);
        let mut out = query_dxgi_memory(luid);
        if self.query.is_invalid() || self.counter.is_invalid() {
            return out;
        }
        // SAFETY: Collects formatted counter array into an aligned scratch buffer owned by `self`.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return out;
            }
            if !self.primed {
                self.primed = true;
                return out;
            }
            let mut buf_size = 0u32;
            let mut item_count = 0u32;
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                None,
            );
            if status != PDH_MORE_DATA || buf_size == 0 || item_count == 0 {
                return out;
            }
            let align = std::mem::align_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let needed = (buf_size as usize).saturating_add(align);
            if self.scratch.len() < needed {
                self.scratch.resize(needed, 0);
            }
            let base = self.scratch.as_mut_ptr();
            let offset = base.align_offset(align);
            if offset == usize::MAX || offset + (buf_size as usize) > self.scratch.len() {
                return out;
            }
            let items_ptr = base.add(offset).cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut actual_size = buf_size;
            let mut actual_count = item_count;
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut actual_size,
                &mut actual_count,
                Some(items_ptr),
            );
            if status != 0 || actual_count == 0 {
                return out;
            }
            let items = std::slice::from_raw_parts(items_ptr, actual_count as usize);
            aggregate_gpu_engines(items, luid, &mut out);
        }
        out
    }
}

impl Default for GpuMonitor {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_instance_luid_and_type(name: &str) -> Option<(u64, &str)> {
    // Example: "pid_1234_luid_0x00000000_0x00014DA3_phys_0_eng_0_engtype_3D"
    let after_luid = name.split("_luid_").nth(1)?;
    let mut parts = after_luid.split('_');
    let high_hex = parts.next()?.strip_prefix("0x").or_else(|| None)?;
    let low_hex = parts.next()?.strip_prefix("0x").or_else(|| None)?;
    let high = u32::from_str_radix(high_hex, 16).ok()?;
    let low = u32::from_str_radix(low_hex, 16).ok()?;
    let luid = (u64::from(high) << 32) | u64::from(low);
    let eng_type = name.split("_engtype_").nth(1)?;
    Some((luid, eng_type))
}

unsafe fn aggregate_gpu_engines(
    items: &[PDH_FMT_COUNTERVALUE_ITEM_W],
    target_luid: Option<u64>,
    out: &mut GpuTelemetry,
) {
    // Sum utilization across processes per (luid, engtype), then take max across engine types.
    let mut matched: HashMap<String, f64> = HashMap::new();
    let mut all_adapters: HashMap<(u64, String), f64> = HashMap::new();

    for item in items {
        if item.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA || item.szName.is_null() {
            continue;
        }
        // SAFETY: `szName` is a valid null-terminated UTF-16 string inside the PDH buffer.
        let Ok(name) = (unsafe { item.szName.to_string() }) else { continue };
        // SAFETY: `PDH_FMT_DOUBLE` was requested and status is valid.
        let val = unsafe { item.FmtValue.Anonymous.doubleValue };
        if !val.is_finite() || val < 0.0 {
            continue;
        }
        let Some((luid, eng_type)) = parse_instance_luid_and_type(&name) else { continue };
        if target_luid == Some(luid) {
            *matched.entry(eng_type.to_string()).or_insert(0.0) += val;
        }
        *all_adapters.entry((luid, eng_type.to_string())).or_insert(0.0) += val;
    }

    let totals: Vec<(String, f64)> = if !matched.is_empty() {
        matched.into_iter().collect()
    } else if !all_adapters.is_empty() {
        // Fallback if target LUID wasn't matched: choose the adapter with the highest busy engine.
        let mut by_luid: HashMap<u64, Vec<(String, f64)>> = HashMap::new();
        for ((luid, eng), sum) in all_adapters {
            by_luid.entry(luid).or_default().push((eng, sum));
        }
        by_luid
            .into_values()
            .max_by(|a, b| {
                let ma = a.iter().map(|(_, v)| *v).fold(0.0f64, f64::max);
                let mb = b.iter().map(|(_, v)| *v).fold(0.0f64, f64::max);
                ma.total_cmp(&mb)
            })
            .unwrap_or_default()
    } else {
        return;
    };

    let mut overall = 0.0f64;
    let mut d3d = 0.0f64;
    let mut encode = 0.0f64;
    let mut decode = 0.0f64;
    let mut has_3d = false;
    let mut has_enc = false;
    let mut has_dec = false;

    for (eng, sum) in totals {
        let clamped = sum.clamp(0.0, 100.0);
        overall = overall.max(clamped);
        let lower = eng.to_ascii_lowercase();
        if lower == "3d" || lower.starts_with("3d") {
            d3d = d3d.max(clamped);
            has_3d = true;
        } else if lower.contains("encode") {
            encode = encode.max(clamped);
            has_enc = true;
        } else if lower.contains("decode") {
            decode = decode.max(clamped);
            has_dec = true;
        }
    }

    out.utilization = Some(overall as f32);
    if has_3d {
        out.engine_3d = Some(d3d as f32);
    }
    if has_enc {
        out.engine_encode = Some(encode as f32);
    }
    if has_dec {
        out.engine_decode = Some(decode as f32);
    }
}

fn query_dxgi_memory(target_luid: Option<u64>) -> GpuTelemetry {
    let mut out = GpuTelemetry::default();
    // SAFETY: Standard DXGI adapter enumeration + `IDXGIAdapter3::QueryVideoMemoryInfo`.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut chosen = None;
        let mut fallback = None;
        let mut index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            let luid = ((desc.AdapterLuid.HighPart as u64) << 32)
                | (desc.AdapterLuid.LowPart as u32 as u64);
            if target_luid == Some(luid) {
                chosen = Some(adapter);
                break;
            }
            if fallback.is_none() {
                fallback = Some(adapter);
            }
        }
        let Some(adapter) = chosen.or(fallback) else { return out };
        let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() else { return out };

        const MIB: f32 = 1024.0 * 1024.0;
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        if adapter3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local).is_ok() {
            out.vram_used_mb = Some(local.CurrentUsage as f32 / MIB);
            out.vram_budget_mb = Some(local.Budget as f32 / MIB);
        }
        let mut nonlocal = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        if adapter3
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut nonlocal)
            .is_ok()
        {
            out.shared_mem_used_mb = Some(nonlocal.CurrentUsage as f32 / MIB);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdh_gpu_engine_instance_names() {
        let (luid, eng) = parse_instance_luid_and_type(
            "pid_4120_luid_0x00000000_0x00014DA3_phys_0_eng_0_engtype_VideoEncode",
        )
        .expect("valid PDH GPU Engine instance");
        assert_eq!(luid, 0x0000_0000_0001_4DA3);
        assert_eq!(eng, "VideoEncode");

        let (luid2, eng2) = parse_instance_luid_and_type(
            "pid_900_luid_0x00000001_0x00000010_phys_0_eng_1_engtype_3D",
        )
        .expect("valid high LUID instance");
        assert_eq!(luid2, 0x0000_0001_0000_0010);
        assert_eq!(eng2, "3D");
    }

    #[test]
    fn gpu_monitor_reads_adapter_telemetry() {
        let mut mon = GpuMonitor::new();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let luid = super::super::d3d_device::preferred_encoder_adapter_luid();
        let sample = mon.sample(luid);
        if let Some(u) = sample.utilization {
            assert!((0.0..=100.0).contains(&u), "utilization out of range: {u}");
        }
        if let Some(budget) = sample.vram_budget_mb {
            assert!(budget >= 0.0, "negative VRAM budget: {budget}");
        }
    }
}
