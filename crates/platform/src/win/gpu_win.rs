//! GPU adapter detection via DXGI on Windows.

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

/// Returns the primary DXGI GPU adapter's display name (e.g. "NVIDIA GeForce RTX 4070").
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
