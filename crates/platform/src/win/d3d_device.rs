//! Shared Direct3D 11 studio device, adapter selection, and DXGI device manager.
//!
//! Sharing one multithread-protected `ID3D11Device` across DXVA video decoding,
//! HLSL scene compositing, video processing (BGRA -> NV12), and hardware MFT
//! encoding keeps video frames GPU-resident with zero cross-adapter copies and
//! zero CPU readbacks on the program output path.
//!
//! Lifetime rule: never store COM/D3D11 objects in `thread_local!` or permanent
//! process-wide strong statics (Windows `DllMain` Loader Lock deadlocks GPU
//! driver teardown). Instead, we store a `Weak<D3dStudioDevice>` so the device
//! stays shared while `Engine` / encoders / readers are alive and drops cleanly
//! during orderly shutdown before process exit.

use anyhow::{Context, Result, ensure};
use parking_lot::{Mutex, MutexGuard};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Weak};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFDXGIDeviceManager, MF_E_NOT_INITIALIZED,
    MFCreateDXGIDeviceManager, MFMediaType_Video, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_FRIENDLY_NAME_Attribute, MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree,
};
use windows::core::Interface;

/// Runtime GPU acceleration mode override (set by UI Settings).
/// 0 = Auto (respect env override, default enabled), 1 = Force GPU, 2 = Force CPU.
static GPU_MODE_OVERRIDE: AtomicU8 = AtomicU8::new(0);

/// Sets an explicit runtime override for D3D11 GPU compositing & encoder input.
/// `None` = automatic (default enabled unless `PHOENIX_LIVE_D3D11=0`).
pub fn set_gpu_acceleration_override(enabled: Option<bool>) {
    let v = match enabled {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    GPU_MODE_OVERRIDE.store(v, Ordering::Relaxed);
}

/// Returns whether D3D11 GPU compositing and DXGI hardware encoder surfaces should be used.
///
/// Enabled by default on Windows. Set `PHOENIX_LIVE_D3D11=0` (or choose CPU fallback in
/// Settings) to force the software compositor and CPU NV12 path.
pub fn gpu_acceleration_enabled() -> bool {
    match std::env::var("PHOENIX_LIVE_D3D11").as_deref() {
        Ok("0") | Ok("false") | Ok("off") => return false,
        Ok("1") | Ok("true") | Ok("on") => return true,
        _ => {}
    }
    match GPU_MODE_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => true,
    }
}

/// Returns whether Windows Graphics Capture (WGC) should be preferred for window sources.
///
/// Enabled by default on Windows. Set `PHOENIX_LIVE_WGC=0` to force PrintWindow fallback.
pub fn wgc_capture_enabled() -> bool {
    !matches!(
        std::env::var("PHOENIX_LIVE_WGC").as_deref(),
        Ok("0") | Ok("false") | Ok("off")
    )
}

#[derive(Clone, Debug)]
pub struct AdapterInfo {
    pub name: String,
    pub luid: u64,
    pub vendor_id: u32,
    pub dedicated_video_memory: usize,
}

/// Thread-safe shared D3D11 device + immediate context + Media Foundation DXGI manager.
pub struct D3dStudioDevice {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: IMFDXGIDeviceManager,
    reset_token: u32,
    context_lock: Mutex<()>,
    adapter: AdapterInfo,
}

// SAFETY: `ID3D11Device` is free-threaded per Direct3D 11 specification; `ID3D11DeviceContext`
// has `ID3D11Multithread::SetMultithreadProtected(true)` enabled and multi-step command
// sequences are additionally serialized by `context_lock`. `IMFDXGIDeviceManager` is
// explicitly designed for cross-thread Media Foundation device sharing.
unsafe impl Send for D3dStudioDevice {}
// SAFETY: See `Send` justification above.
unsafe impl Sync for D3dStudioDevice {}

static SHARED_DEVICE: Mutex<Option<Weak<D3dStudioDevice>>> = Mutex::new(None);

impl D3dStudioDevice {
    /// Returns the shared D3D11 studio device, creating it on the adapter matching the
    /// preferred hardware video encoder (or primary GPU if no hardware encoder exists).
    /// Automatically recreates the device if a GPU TDR / device removal occurred.
    pub fn shared() -> Result<Arc<Self>> {
        let mut guard = SHARED_DEVICE.lock();
        if let Some(weak) = guard.as_ref()
            && let Some(existing) = weak.upgrade()
        {
            if !existing.is_device_removed() {
                return Ok(existing);
            }
            log::warn!("D3D11 studio device removed (GPU reset); recreating");
        }
        let preferred_luid = preferred_encoder_adapter_luid();
        let created = Arc::new(Self::open_for_luid(preferred_luid)?);
        *guard = Some(Arc::downgrade(&created));
        Ok(created)
    }

    /// Returns the shared studio device if its adapter matches `required_luid` (or if
    /// `required_luid` is `None`); otherwise opens a dedicated device on `required_luid`.
    pub fn for_luid(required_luid: Option<u64>) -> Result<Arc<Self>> {
        if let Ok(shared) = Self::shared()
            && (required_luid.is_none() || required_luid == Some(shared.adapter.luid))
        {
            return Ok(shared);
        }
        Ok(Arc::new(Self::open_for_luid(required_luid)?))
    }

    /// Opens a fresh `D3dStudioDevice` on the adapter matching `target_luid` (or adapter 0).
    pub fn open_for_luid(target_luid: Option<u64>) -> Result<Self> {
        super::aac::ensure_mf();
        // SAFETY: Standard DXGI adapter enumeration, D3D11 device creation with
        // multithread protection, and MF DXGI device manager binding.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let factory: IDXGIFactory1 = CreateDXGIFactory1().context("CreateDXGIFactory1")?;
            let (adapter, info) = select_adapter(&factory, target_luid)?;

            let levels: [D3D_FEATURE_LEVEL; 2] =
                [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let mut dev = None;
            let mut ctx = None;
            let hr = D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            );
            if hr.is_err() {
                // Retry at FL 11_0 in case the driver rejects 11_1.
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    None,
                    Some(&mut ctx),
                )
                .context("D3D11CreateDevice")?;
            }
            let device = dev.context("missing D3D11 device")?;
            let context = ctx.context("missing D3D11 immediate context")?;
            if let Ok(mt) = context.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let mut reset_token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)
                .context("MFCreateDXGIDeviceManager")?;
            let manager = manager.context("missing IMFDXGIDeviceManager")?;
            manager
                .ResetDevice(&device, reset_token)
                .context("IMFDXGIDeviceManager::ResetDevice")?;

            log::info!(
                "D3D11 studio device ready: {} (LUID=0x{:016x}, VRAM={} MiB)",
                info.name,
                info.luid,
                info.dedicated_video_memory / (1024 * 1024),
            );

            Ok(Self {
                device,
                context,
                manager,
                reset_token,
                context_lock: Mutex::new(()),
                adapter: info,
            })
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub fn dxgi_manager(&self) -> &IMFDXGIDeviceManager {
        &self.manager
    }

    pub fn reset_token(&self) -> u32 {
        self.reset_token
    }

    pub fn adapter(&self) -> &AdapterInfo {
        &self.adapter
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter.name
    }

    pub fn adapter_luid(&self) -> u64 {
        self.adapter.luid
    }

    /// Serializes a multi-step immediate-context sequence on this device.
    pub fn lock_context(&self) -> MutexGuard<'_, ()> {
        self.context_lock.lock()
    }

    /// True when the underlying D3D11 device has been removed (e.g. GPU driver TDR/reset).
    pub fn is_device_removed(&self) -> bool {
        // SAFETY: `GetDeviceRemovedReason` is a read-only status query on a valid device.
        unsafe { self.device.GetDeviceRemovedReason().is_err() }
    }

    /// True if `other` wraps the exact same underlying `ID3D11Device` COM object.
    pub fn same_device(&self, other: &Self) -> bool {
        self.device.as_raw() == other.device.as_raw()
    }

    /// Clears the weak cache entry if a caller detects device loss and wants a fresh device.
    pub fn invalidate_shared() {
        *SHARED_DEVICE.lock() = None;
    }
}

unsafe fn select_adapter(
    factory: &IDXGIFactory1,
    target_luid: Option<u64>,
) -> Result<(IDXGIAdapter1, AdapterInfo)> {
    // SAFETY: Caller passes a valid `IDXGIFactory1`.
    unsafe {
        let mut fallback: Option<(IDXGIAdapter1, AdapterInfo)> = None;
        let mut index = 0u32;
        while let Ok(candidate) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = candidate.GetDesc1() else { continue };
            let luid = ((desc.AdapterLuid.HighPart as u64) << 32)
                | (desc.AdapterLuid.LowPart as u32 as u64);
            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len])
                .trim()
                .to_string();
            let info = AdapterInfo {
                name: if name.is_empty() {
                    "Direct3D 11 GPU".into()
                } else {
                    name
                },
                luid,
                vendor_id: desc.VendorId,
                dedicated_video_memory: desc.DedicatedVideoMemory,
            };
            if target_luid == Some(luid) {
                return Ok((candidate, info));
            }
            if fallback.is_none() {
                fallback = Some((candidate, info));
            }
        }
        ensure!(fallback.is_some(), "no DXGI adapter available");
        Ok(fallback.unwrap())
    }
}

/// Finds the DXGI adapter LUID of the highest-priority hardware H.264 encoder MFT
/// (NVIDIA NVENC > AMD AMF > Intel Quick Sync) so compositing, decoding, and encoding
/// all run on the same GPU adapter on hybrid laptops.
pub fn preferred_encoder_adapter_luid() -> Option<u64> {
    if !super::aac::ensure_mf() {
        return None;
    }
    // SAFETY: Enumerates hardware H.264 encoder MFTs and reads friendly name + adapter LUID.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let out_reg = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };
        let mut raw_acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        let hr = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&out_reg),
            &mut raw_acts,
            &mut count,
        );
        if hr.is_err() {
            if let Err(e) = hr
                && e.code() == MF_E_NOT_INITIALIZED
            {
                log::debug!("MF not initialized while probing encoder adapter LUID");
            }
            return None;
        }
        if raw_acts.is_null() || count == 0 {
            return None;
        }
        let slice = std::slice::from_raw_parts_mut(raw_acts, count as usize);
        let mut best: Option<(u8, Option<u64>, Option<u32>)> = None;
        for slot in slice.iter_mut() {
            let Some(act) = slot.take() else { continue };
            let Ok(attrs) = act.cast::<IMFAttributes>() else { continue };
            let luid = attrs.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok();
            let name = attr_string(&attrs, &MFT_FRIENDLY_NAME_Attribute)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let (rank, vendor_id) = if name.contains("nvidia") || name.contains("nvenc") {
                (0u8, Some(0x10DEu32))
            } else if name.contains("amd") || name.contains("amf") {
                (1u8, Some(0x1002u32))
            } else if name.contains("intel") || name.contains("quick sync") {
                (2u8, Some(0x8086u32))
            } else {
                (3u8, None)
            };
            if best.is_none_or(|(best_rank, best_luid, _)| {
                rank < best_rank || (rank == best_rank && luid.is_some() && best_luid.is_none())
            }) {
                best = Some((rank, luid, vendor_id));
            }
        }
        CoTaskMemFree(Some(raw_acts.cast()));
        let (_, luid, vendor_id) = best?;
        if luid.is_some() {
            return luid;
        }
        // `MFTEnumEx` often omits `MFT_ENUM_ADAPTER_LUID`; match the hardware encoder vendor
        // against DXGI adapters so hybrid laptops pick the discrete GPU (e.g. RTX 4060).
        let wanted_vendor = vendor_id?;
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.VendorId == wanted_vendor {
                return Some(
                    ((desc.AdapterLuid.HighPart as u64) << 32)
                        | (desc.AdapterLuid.LowPart as u32 as u64),
                );
            }
        }
        None
    }
}

unsafe fn attr_string(attrs: &IMFAttributes, key: &windows::core::GUID) -> Option<String> {
    // SAFETY: Caller passes a valid `IMFAttributes`.
    unsafe {
        let mut pwstr = windows::core::PWSTR::null();
        let mut len = 0u32;
        attrs.GetAllocatedString(key, &mut pwstr, &mut len).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast()));
        s
    }
}
