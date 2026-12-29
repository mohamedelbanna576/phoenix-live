//! Windows video pixel buffers (CPU BGRA, CPU NV12, GPU D3D11 BGRA/NV12) and pools (mirrors macOS `cv`).

use super::d3d_device::D3dStudioDevice;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11RenderTargetView, ID3D11ShaderResourceView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
    DXGI_SAMPLE_DESC,
};

static NEXT_BUF_ID: AtomicU64 = AtomicU64::new(1);

/// Color matrix for YUV video frames and encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt709,
    Bt601,
    Bt2020,
}

/// Thread-safe pool of reusable `Vec<u8>` buffers to avoid per-frame `VirtualAlloc` page faults.
pub struct BytesPool {
    max_entries: usize,
    entries: Mutex<Vec<Vec<u8>>>,
}

impl BytesPool {
    pub fn new(max_entries: usize) -> Arc<Self> {
        Arc::new(Self {
            max_entries: max_entries.max(1),
            entries: Mutex::new(Vec::with_capacity(max_entries.max(1))),
        })
    }

    /// Returns a buffer of exact length `len`, reusing an existing allocation when available.
    pub fn take(&self, len: usize) -> Vec<u8> {
        let mut guard = self.entries.lock();
        if let Some(ix) = guard.iter().position(|b| b.len() == len) {
            return guard.swap_remove(ix);
        }
        if let Some(mut buf) = guard.pop() {
            if buf.capacity() >= len && buf.capacity() <= len.saturating_mul(2) {
                buf.resize(len, 0);
                return buf;
            }
        }
        vec![0u8; len]
    }

    /// For full overwrites, avoid clearing several megabytes before copying the frame.
    pub(super) fn take_empty(&self, len: usize) -> Vec<u8> {
        let mut guard = self.entries.lock();
        if let Some(ix) = guard.iter().position(|b| b.capacity() >= len && b.capacity() <= len.saturating_mul(2)) {
            let mut buf = guard.swap_remove(ix);
            buf.clear();
            return buf;
        }
        drop(guard);
        Vec::with_capacity(len)
    }

    /// Returns a buffer to the pool if capacity permits.
    pub fn recycle(&self, buf: Vec<u8>) {
        if buf.capacity() == 0 {
            return;
        }
        let mut guard = self.entries.lock();
        if guard.len() < self.max_entries {
            guard.push(buf);
        }
    }
}

/// Owned D3D11 GPU texture with cached shader/render-target views.
pub struct GpuTextureInner {
    pub device: Arc<D3dStudioDevice>,
    pub texture: ID3D11Texture2D,
    pub srv0: Option<ID3D11ShaderResourceView>,
    pub srv1: Option<ID3D11ShaderResourceView>,
    pub rtv: Option<ID3D11RenderTargetView>,
    pub width: u32,
    pub height: u32,
    pub is_nv12: bool,
}

// SAFETY: `ID3D11Texture2D`, SRV, and RTV handles are free-threaded immutable COM objects
// on a multithread-protected `ID3D11Device`; context mutations serialize via `device.lock_context()`.
unsafe impl Send for GpuTextureInner {}
// SAFETY: See `Send` justification above.
unsafe impl Sync for GpuTextureInner {}

/// Thread-safe pool of D3D11 textures (either BGRA8 render targets or NV12 shader textures).
pub struct GpuTexturePool {
    max_entries: usize,
    entries: Mutex<Vec<GpuTextureInner>>,
}

impl GpuTexturePool {
    pub fn new(max_entries: usize) -> Arc<Self> {
        Arc::new(Self {
            max_entries: max_entries.max(1),
            entries: Mutex::new(Vec::with_capacity(max_entries.max(1))),
        })
    }

    /// Acquires a pooled `DXGI_FORMAT_B8G8R8A8_UNORM` texture usable as both RTV and SRV.
    pub fn acquire_bgra_rt(
        self: &Arc<Self>,
        device: &Arc<D3dStudioDevice>,
        width: u32,
        height: u32,
    ) -> Result<GpuTexture> {
        {
            let mut guard = self.entries.lock();
            guard.retain(|e| {
                !e.is_nv12
                    && e.width == width
                    && e.height == height
                    && e.device.same_device(device)
                    && !e.device.is_device_removed()
            });
            if let Some(inner) = guard.pop() {
                return Ok(GpuTexture { inner: Some(inner), pool: Some(Arc::clone(self)) });
            }
        }
        // SAFETY: Creates a standard default-usage BGRA8 texture + RTV + SRV on `device`.
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            device
                .device()
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .context("CreateTexture2D(BGRA RT)")?;
            let texture = tex.context("missing BGRA RT texture")?;
            let mut rtv = None;
            device
                .device()
                .CreateRenderTargetView(&texture, None, Some(&mut rtv))
                .context("CreateRenderTargetView(BGRA)")?;
            let mut srv = None;
            device
                .device()
                .CreateShaderResourceView(&texture, None, Some(&mut srv))
                .context("CreateShaderResourceView(BGRA)")?;
            Ok(GpuTexture {
                inner: Some(GpuTextureInner {
                    device: Arc::clone(device),
                    texture,
                    srv0: srv,
                    srv1: None,
                    rtv,
                    width,
                    height,
                    is_nv12: false,
                }),
                pool: Some(Arc::clone(self)),
            })
        }
    }

    /// Acquires a pooled single-slice `DXGI_FORMAT_NV12` texture with `R8_UNORM` (Y) and
    /// `R8G8_UNORM` (UV) shader resource views (e.g. for zero-CPU DXVA hardware video decode).
    pub fn acquire_nv12_srv(
        self: &Arc<Self>,
        device: &Arc<D3dStudioDevice>,
        width: u32,
        height: u32,
    ) -> Result<GpuTexture> {
        let width = (width & !1).max(2);
        let height = (height & !1).max(2);
        {
            let mut guard = self.entries.lock();
            guard.retain(|e| {
                e.is_nv12
                    && e.width == width
                    && e.height == height
                    && e.device.same_device(device)
                    && !e.device.is_device_removed()
            });
            if let Some(inner) = guard.pop() {
                return Ok(GpuTexture { inner: Some(inner), pool: Some(Arc::clone(self)) });
            }
        }
        // SAFETY: Creates a default-usage NV12 texture with Y (R8_UNORM) & UV (R8G8_UNORM) SRVs.
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            device
                .device()
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .context("CreateTexture2D(NV12 SRV)")?;
            let texture = tex.context("missing NV12 SRV texture")?;

            let mut y_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            y_desc.Anonymous.Texture2D.MipLevels = 1;
            let mut y_srv = None;
            device
                .device()
                .CreateShaderResourceView(&texture, Some(&y_desc), Some(&mut y_srv))
                .context("CreateShaderResourceView(NV12 Y)")?;

            let mut uv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            uv_desc.Anonymous.Texture2D.MipLevels = 1;
            let mut uv_srv = None;
            device
                .device()
                .CreateShaderResourceView(&texture, Some(&uv_desc), Some(&mut uv_srv))
                .context("CreateShaderResourceView(NV12 UV)")?;

            Ok(GpuTexture {
                inner: Some(GpuTextureInner {
                    device: Arc::clone(device),
                    texture,
                    srv0: y_srv,
                    srv1: uv_srv,
                    rtv: None,
                    width,
                    height,
                    is_nv12: true,
                }),
                pool: Some(Arc::clone(self)),
            })
        }
    }

    pub fn clear(&self) {
        self.entries.lock().clear();
    }

    fn recycle(&self, inner: GpuTextureInner) {
        if inner.device.is_device_removed() {
            return;
        }
        let mut guard = self.entries.lock();
        if guard.len() < self.max_entries {
            guard.push(inner);
        }
    }
}

/// GPU-resident D3D11 texture handle that automatically returns to its pool on drop.
pub struct GpuTexture {
    inner: Option<GpuTextureInner>,
    pool: Option<Arc<GpuTexturePool>>,
}

impl std::fmt::Debug for GpuTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(i) = &self.inner {
            write!(f, "GpuTexture({}x{}, nv12={})", i.width, i.height, i.is_nv12)
        } else {
            write!(f, "GpuTexture(dropped)")
        }
    }
}

impl GpuTexture {
    pub fn inner(&self) -> &GpuTextureInner {
        self.inner.as_ref().expect("GpuTexture live until drop")
    }

    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.inner().texture
    }

    pub fn device(&self) -> &Arc<D3dStudioDevice> {
        &self.inner().device
    }

    pub fn srv0(&self) -> Option<&ID3D11ShaderResourceView> {
        self.inner().srv0.as_ref()
    }

    pub fn srv1(&self) -> Option<&ID3D11ShaderResourceView> {
        self.inner().srv1.as_ref()
    }

    pub fn rtv(&self) -> Option<&ID3D11RenderTargetView> {
        self.inner().rtv.as_ref()
    }
}

impl Drop for GpuTexture {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take()
            && let Some(pool) = self.pool.take()
        {
            pool.recycle(inner);
        }
    }
}

pub enum PixelBacking {
    Bgra {
        data: Vec<u8>,
        pool: Option<Arc<BytesPool>>,
    },
    Nv12Cpu {
        data: Vec<u8>,
        y_stride: usize,
        uv_offset: usize,
        matrix: ColorMatrix,
        full_range: bool,
        pool: Option<Arc<BytesPool>>,
    },
    GpuBgra(GpuTexture),
    GpuNv12 {
        tex: GpuTexture,
        matrix: ColorMatrix,
        full_range: bool,
    },
    OpaqueLayers(Vec<(PixelBuffer, usize, usize)>),
}

impl std::fmt::Debug for PixelBacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bgra { data, .. } => write!(f, "Bgra({} bytes)", data.len()),
            Self::Nv12Cpu { data, y_stride, matrix, full_range, .. } => {
                write!(f, "Nv12Cpu({} bytes, stride={y_stride}, {matrix:?}, full={full_range})", data.len())
            }
            Self::GpuBgra(tex) => write!(f, "GpuBgra({tex:?})"),
            Self::GpuNv12 { tex, matrix, full_range } => {
                write!(f, "GpuNv12({tex:?}, {matrix:?}, full={full_range})")
            }
            Self::OpaqueLayers(layers) => write!(f, "OpaqueLayers({})", layers.len()),
        }
    }
}

#[derive(Debug)]
pub struct PixelBufferData {
    pub id: u64,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    /// True when every pixel is known to have alpha == 255 (e.g. display/camera/video frames).
    pub opaque: bool,
    pub(super) backing: PixelBacking,
    flattened: OnceLock<Vec<u8>>,
}

impl Drop for PixelBufferData {
    fn drop(&mut self) {
        match &mut self.backing {
            PixelBacking::Bgra { data, pool: Some(pool) }
            | PixelBacking::Nv12Cpu { data, pool: Some(pool), .. } => {
                let recycled = std::mem::take(data);
                pool.recycle(recycled);
            }
            _ => {}
        }
    }
}

/// Thread-safe, zero-copy-cloneable video frame buffer (CPU BGRA, CPU NV12, or GPU D3D11).
#[derive(Clone, Debug)]
pub struct PixelBuffer(pub Arc<PixelBufferData>);

impl PartialEq for PixelBuffer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PixelBuffer {}

impl PixelBuffer {
    pub fn new_bgra(width: usize, height: usize, bgra: Vec<u8>) -> Option<Self> {
        Self::new_bgra_with_pool(width, height, bgra, false, None)
    }

    pub fn new_bgra_opaque(width: usize, height: usize, bgra: Vec<u8>) -> Option<Self> {
        Self::new_bgra_with_pool(width, height, bgra, true, None)
    }

    pub fn new_bgra_pooled(
        width: usize,
        height: usize,
        bgra: Vec<u8>,
        opaque: bool,
        pool: Arc<BytesPool>,
    ) -> Option<Self> {
        Self::new_bgra_with_pool(width, height, bgra, opaque, Some(pool))
    }

    fn new_bgra_with_pool(
        width: usize,
        height: usize,
        bgra: Vec<u8>,
        opaque: bool,
        pool: Option<Arc<BytesPool>>,
    ) -> Option<Self> {
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData {
            id,
            width,
            height,
            stride,
            opaque,
            backing: PixelBacking::Bgra { data: bgra, pool },
            flattened: OnceLock::new(),
        })))
    }

    pub fn new_bgra_strided(width: usize, height: usize, stride: usize, bgra: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || stride < width.checked_mul(4)? || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData {
            id,
            width,
            height,
            stride,
            opaque: false,
            backing: PixelBacking::Bgra { data: bgra, pool: None },
            flattened: OnceLock::new(),
        })))
    }

    /// Creates a CPU-backed planar NV12 frame (Y plane followed by interleaved UV plane).
    pub fn new_nv12_cpu(
        width: usize,
        height: usize,
        y_stride: usize,
        uv_offset: usize,
        data: Vec<u8>,
        matrix: ColorMatrix,
        full_range: bool,
        pool: Option<Arc<BytesPool>>,
    ) -> Option<Self> {
        if width < 2 || height < 2 || y_stride < width {
            return None;
        }
        let uv_h = height.div_ceil(2);
        let needed = uv_offset.checked_add(y_stride.checked_mul(uv_h)?)?;
        if uv_offset < y_stride.checked_mul(height)? || data.len() < needed {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData {
            id,
            width,
            height,
            stride: width * 4,
            opaque: true,
            backing: PixelBacking::Nv12Cpu { data, y_stride, uv_offset, matrix, full_range, pool },
            flattened: OnceLock::new(),
        })))
    }

    /// Creates a GPU-resident `DXGI_FORMAT_B8G8R8A8_UNORM` D3D11 frame.
    pub fn new_gpu_bgra(tex: GpuTexture, opaque: bool) -> Self {
        let (width, height) = (tex.inner().width as usize, tex.inner().height as usize);
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Self(Arc::new(PixelBufferData {
            id,
            width,
            height,
            stride: width * 4,
            opaque,
            backing: PixelBacking::GpuBgra(tex),
            flattened: OnceLock::new(),
        }))
    }

    /// Creates a GPU-resident `DXGI_FORMAT_NV12` D3D11 frame (e.g. DXVA hardware video decode).
    pub fn new_gpu_nv12(
        tex: GpuTexture,
        visible_width: usize,
        visible_height: usize,
        matrix: ColorMatrix,
        full_range: bool,
    ) -> Self {
        let width = visible_width.min(tex.inner().width as usize).max(2);
        let height = visible_height.min(tex.inner().height as usize).max(2);
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Self(Arc::new(PixelBufferData {
            id,
            width,
            height,
            stride: width * 4,
            opaque: true,
            backing: PixelBacking::GpuNv12 { tex, matrix, full_range },
            flattened: OnceLock::new(),
        }))
    }

    pub fn solid(width: usize, height: usize, rgb: u32) -> Option<Self> {
        let count = width.checked_mul(height)?;
        if count == 0 {
            return None;
        }
        let r = ((rgb >> 16) & 0xFF) as u8;
        let g = ((rgb >> 8) & 0xFF) as u8;
        let b = (rgb & 0xFF) as u8;
        let mut bgra = Vec::with_capacity(count * 4);
        for _ in 0..count {
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
        Self::new_bgra_opaque(width, height, bgra)
    }

    pub fn width(&self) -> usize {
        self.0.width
    }

    pub fn height(&self) -> usize {
        self.0.height
    }

    pub fn stride(&self) -> usize {
        self.0.stride
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self.0.backing, PixelBacking::GpuBgra(_) | PixelBacking::GpuNv12 { .. })
    }

    pub fn is_planar(&self) -> bool {
        matches!(
            self.0.backing,
            PixelBacking::Nv12Cpu { .. } | PixelBacking::GpuNv12 { .. }
        )
    }

    pub fn is_layered(&self) -> bool {
        matches!(self.0.backing, PixelBacking::OpaqueLayers(_))
    }

    pub(super) fn backing(&self) -> &PixelBacking {
        &self.0.backing
    }

    pub(super) fn gpu_bgra(&self) -> Option<&GpuTexture> {
        match &self.0.backing {
            PixelBacking::GpuBgra(tex) => Some(tex),
            _ => None,
        }
    }

    /// Returns a reference to CPU NV12 planes if this frame is CPU NV12-backed.
    pub fn nv12_cpu_planes(&self) -> Option<(&[u8], usize, usize, ColorMatrix, bool)> {
        match &self.0.backing {
            PixelBacking::Nv12Cpu { data, y_stride, uv_offset, matrix, full_range, .. } => {
                Some((data.as_slice(), *y_stride, *uv_offset, *matrix, *full_range))
            }
            _ => None,
        }
    }

    /// Returns top-down BGRA pixels. For GPU or NV12 frames, lazily converts / reads back once.
    pub fn bgra(&self) -> &[u8] {
        if let PixelBacking::Bgra { data, .. } = &self.0.backing {
            return data;
        }
        self.0.flattened.get_or_init(|| match &self.0.backing {
            PixelBacking::Bgra { .. } => unreachable!(),
            PixelBacking::OpaqueLayers(layers) => {
                let mut dst = vec![0; self.stride() * self.height()];
                for (frame, x, y) in layers {
                    for row in 0..frame.height() {
                        let offset = (row + y) * self.stride() + x * 4;
                        let src = row * frame.stride();
                        let len = frame.width() * 4;
                        dst[offset..offset + len].copy_from_slice(&frame.bgra()[src..src + len]);
                    }
                }
                dst
            }
            PixelBacking::Nv12Cpu { data, y_stride, uv_offset, matrix, full_range, .. } => {
                nv12_to_bgra(data, self.width(), self.height(), *y_stride, *uv_offset, *matrix, *full_range)
            }
            PixelBacking::GpuBgra(tex) => {
                readback_gpu_bgra(tex, self.width(), self.height())
                    .unwrap_or_else(|| vec![0u8; self.width() * self.height() * 4])
            }
            PixelBacking::GpuNv12 { tex, matrix, full_range } => {
                readback_gpu_nv12_as_bgra(tex, self.width(), self.height(), *matrix, *full_range)
                    .unwrap_or_else(|| vec![0u8; self.width() * self.height() * 4])
            }
        })
    }

    /// Returns tightly-packed `width * height * 4` BGRA bytes as an owned `Vec<u8>`.
    pub fn to_tight_bgra(&self) -> Option<Vec<u8>> {
        let w = self.width();
        let h = self.height();
        let row_bytes = w.checked_mul(4)?;
        let total = row_bytes.checked_mul(h)?;
        let src = self.bgra();
        let stride = self.stride();
        if stride == row_bytes && src.len() >= total {
            Some(src[..total].to_vec())
        } else if src.len() >= stride.checked_mul(h)? {
            let mut out = vec![0u8; total];
            for y in 0..h {
                out[y * row_bytes..(y + 1) * row_bytes]
                    .copy_from_slice(&src[y * stride..y * stride + row_bytes]);
            }
            Some(out)
        } else {
            None
        }
    }

    /// Consumes `self` and returns tight `width * height * 4` BGRA bytes with zero copy
    /// whenever `self` is uniquely owned and already tight CPU BGRA.
    pub fn into_tight_bgra(self) -> Option<Vec<u8>> {
        let w = self.width();
        let h = self.height();
        let row_bytes = w.checked_mul(4)?;
        let total = row_bytes.checked_mul(h)?;
        if self.stride() == row_bytes {
            match Arc::try_unwrap(self.0) {
                Ok(mut data) => {
                    if let PixelBacking::Bgra { data: vec, pool } = &mut data.backing
                        && vec.len() >= total
                    {
                        *pool = None;
                        let mut out = std::mem::take(vec);
                        out.truncate(total);
                        return Some(out);
                    }
                    return PixelBuffer(Arc::new(data)).to_tight_bgra();
                }
                Err(arc) => return PixelBuffer(arc).to_tight_bgra(),
            }
        }
        self.to_tight_bgra()
    }

    /// Defer compositing until the encoder uploads the layers or a CPU consumer reads them.
    pub fn opaque_layers(layers: Vec<(Self, usize, usize)>) -> Option<Self> {
        let (base, 0, 0) = layers.first()? else { return None };
        let (width, height) = (base.width(), base.height());
        for (frame, x, y) in &layers {
            if !frame.is_opaque()
                || frame.is_layered()
                || frame.is_gpu()
                || frame.is_planar()
                || x.checked_add(frame.width())? > width
                || y.checked_add(frame.height())? > height
            {
                return None;
            }
        }
        Some(Self(Arc::new(PixelBufferData {
            id: NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            stride: width * 4,
            opaque: true,
            backing: PixelBacking::OpaqueLayers(layers),
            flattened: OnceLock::new(),
        })))
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn is_opaque(&self) -> bool {
        self.0.opaque
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Convert frame into BT.709 video-range NV12 (for H.264 Media Foundation encoder).
    pub fn to_nv12(&self, target_w: usize, target_h: usize) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_nv12_into(target_w, target_h, &mut out);
        out
    }

    /// Convert frame into BT.709 video-range NV12, reusing `out` without reallocating.
    pub fn write_nv12_into(&self, target_w: usize, target_h: usize, out: &mut Vec<u8>) {
        let w = (target_w & !1).max(2);
        let h = (target_h & !1).max(2);
        let y_size = w * h;
        let total = y_size + y_size / 2;
        if out.len() != total {
            out.resize(total, 0);
        }

        // Fast path: already CPU NV12 at matching size and standard studio BT.709 range.
        if let PixelBacking::Nv12Cpu {
            data,
            y_stride,
            uv_offset,
            matrix: ColorMatrix::Bt709,
            full_range: false,
            ..
        } = &self.0.backing
            && self.0.width == w
            && self.0.height == h
        {
            let (y_dst, uv_dst) = out.split_at_mut(y_size);
            if *y_stride == w {
                y_dst.copy_from_slice(&data[..y_size]);
                uv_dst.copy_from_slice(&data[*uv_offset..*uv_offset + y_size / 2]);
            } else {
                for row in 0..h {
                    y_dst[row * w..(row + 1) * w]
                        .copy_from_slice(&data[row * *y_stride..row * *y_stride + w]);
                }
                for row in 0..(h / 2) {
                    let s = *uv_offset + row * *y_stride;
                    uv_dst[row * w..(row + 1) * w].copy_from_slice(&data[s..s + w]);
                }
            }
            return;
        }

        let (y_plane, uv_plane) = out.split_at_mut(y_size);
        let src_w = self.0.width;
        let src_h = self.0.height;
        let src_stride = self.0.stride;
        let src = self.bgra();

        if src_w == w && src_h == h {
            type Converter = unsafe fn(&[u8], &[u8], &mut [u8], &mut [u8], &mut [u8]);
            let convert: Converter = convert_rows;
            #[cfg(target_arch = "x86_64")]
            let convert: Converter =
                if is_x86_feature_detected!("avx2") { convert_rows_avx2 } else { convert };
            // Process 2 rows at a time to maximize L1 cache locality.
            for pair in 0..(h / 2) {
                let row0 = pair * 2;
                let s0 = &src[row0 * src_stride..row0 * src_stride + w * 4];
                let s1 = &src[(row0 + 1) * src_stride..(row0 + 1) * src_stride + w * 4];
                let (y0, y1) = y_plane[row0 * w..(row0 + 2) * w].split_at_mut(w);
                let uv = &mut uv_plane[pair * w..(pair + 1) * w];
                // SAFETY: The AVX2 implementation is selected only after CPU detection.
                unsafe { convert(s0, s1, y0, y1, uv) };
            }
        } else {
            for row in 0..h {
                let sy = (row * src_h / h).min(src_h - 1);
                let srow = &src[sy * src_stride..];
                let yrow = &mut y_plane[row * w..(row + 1) * w];
                for x in 0..w {
                    let sx = (x * src_w / w).min(src_w - 1);
                    let px = sx * 4;
                    let b = srow[px] as i32;
                    let g = srow[px + 1] as i32;
                    let r = srow[px + 2] as i32;
                    yrow[x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
                }
            }
            for row in (0..h).step_by(2) {
                let sy = (row * src_h / h).min(src_h - 1);
                let srow = &src[sy * src_stride..];
                let uvrow = &mut uv_plane[(row / 2) * w..(row / 2 + 1) * w];
                for x in (0..w).step_by(2) {
                    let sx = (x * src_w / w).min(src_w - 1);
                    let px = sx * 4;
                    let b = srow[px] as i32;
                    let g = srow[px + 1] as i32;
                    let r = srow[px + 2] as i32;
                    uvrow[x] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128) as u8;
                    uvrow[x + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
                }
            }
        }
    }
}

/// CPU NV12 -> BGRA fallback conversion (only called when a CPU consumer reads an NV12 frame).
pub fn nv12_to_bgra(
    data: &[u8],
    width: usize,
    height: usize,
    y_stride: usize,
    uv_offset: usize,
    matrix: ColorMatrix,
    full_range: bool,
) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let (y_off, y_scale, c_scale) = if full_range {
        (0.0f32, 1.0f32, 1.0f32)
    } else {
        (16.0f32, 255.0 / 219.0, 255.0 / 224.0)
    };
    let (kr_v, kg_u, kg_v, kb_u) = match matrix {
        ColorMatrix::Bt601 => (1.402f32, -0.344136f32, -0.714136f32, 1.772f32),
        ColorMatrix::Bt709 => (1.5748f32, -0.187324f32, -0.468124f32, 1.8556f32),
        ColorMatrix::Bt2020 => (1.4746f32, -0.164553f32, -0.571353f32, 1.8814f32),
    };
    for y in 0..height {
        let y_row = y * y_stride;
        let uv_row = uv_offset + (y / 2) * y_stride;
        let dst_row = y * width * 4;
        for x in 0..width {
            let yv = (data[y_row + x] as f32 - y_off) * y_scale;
            let uv_i = uv_row + (x & !1);
            let u = (data[uv_i] as f32 - 128.0) * c_scale;
            let v = (data[uv_i + 1] as f32 - 128.0) * c_scale;
            let r = (yv + kr_v * v).clamp(0.0, 255.0).round() as u8;
            let g = (yv + kg_u * u + kg_v * v).clamp(0.0, 255.0).round() as u8;
            let b = (yv + kb_u * u).clamp(0.0, 255.0).round() as u8;
            let di = dst_row + x * 4;
            out[di] = b;
            out[di + 1] = g;
            out[di + 2] = r;
            out[di + 3] = 255;
        }
    }
    out
}

fn readback_gpu_bgra(tex: &GpuTexture, width: usize, height: usize) -> Option<Vec<u8>> {
    let dev = tex.device();
    if dev.is_device_removed() {
        return None;
    }
    // SAFETY: Creates a temporary staging texture matching `tex`, copies via locked context, and unmaps.
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: tex.inner().width,
            Height: tex.inner().height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        dev.device().CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
        let staging = staging?;

        let _lock = dev.lock_context();
        dev.context().CopyResource(&staging, tex.texture());
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        dev.context()
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .ok()?;
        let pitch = mapped.RowPitch as usize;
        let row_bytes = width * 4;
        let out = if !mapped.pData.is_null() && pitch >= row_bytes {
            let mut dst = vec![0u8; row_bytes * height];
            let src_base = mapped.pData.cast::<u8>();
            for y in 0..height {
                std::ptr::copy_nonoverlapping(
                    src_base.add(y * pitch),
                    dst.as_mut_ptr().add(y * row_bytes),
                    row_bytes,
                );
            }
            Some(dst)
        } else {
            None
        };
        dev.context().Unmap(&staging, 0);
        out
    }
}

fn readback_gpu_nv12_as_bgra(
    tex: &GpuTexture,
    width: usize,
    height: usize,
    matrix: ColorMatrix,
    full_range: bool,
) -> Option<Vec<u8>> {
    let dev = tex.device();
    if dev.is_device_removed() {
        return None;
    }
    // SAFETY: Creates a temporary NV12 staging texture, copies on locked context, maps, and converts.
    unsafe {
        let tw = tex.inner().width;
        let th = tex.inner().height;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: tw,
            Height: th,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        dev.device().CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
        let staging = staging?;

        let _lock = dev.lock_context();
        dev.context().CopyResource(&staging, tex.texture());
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        dev.context()
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .ok()?;
        let pitch = mapped.RowPitch as usize;
        let uv_offset = pitch * th as usize;
        let total_rows = th as usize + (th as usize / 2);
        let out = if !mapped.pData.is_null() && pitch >= width {
            let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * total_rows);
            Some(nv12_to_bgra(slice, width, height, pitch, uv_offset, matrix, full_range))
        } else {
            None
        };
        dev.context().Unmap(&staging, 0);
        out
    }
}

/// Simple buffer pool matching macOS `BufferPool` shape, backed by `BytesPool`.
pub struct BufferPool {
    pub width: u32,
    pub height: u32,
    bytes: Arc<BytesPool>,
}

impl BufferPool {
    pub fn new(width: u32, height: u32, _format: u32, _matrix: ColorMatrix) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self { width, height, bytes: BytesPool::new(4) })
    }

    pub fn next(&self) -> Option<PixelBuffer> {
        let len = (self.width as usize).checked_mul(self.height as usize)?.checked_mul(4)?;
        let buf = self.bytes.take(len);
        PixelBuffer::new_bgra_pooled(
            self.width as usize,
            self.height as usize,
            buf,
            false,
            Arc::clone(&self.bytes),
        )
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convert_rows_avx2(s0: &[u8], s1: &[u8], y0: &mut [u8], y1: &mut [u8], uv: &mut [u8]) {
    convert_rows(s0, s1, y0, y1, uv);
}

#[inline(always)]
fn convert_rows(s0: &[u8], s1: &[u8], y0: &mut [u8], y1: &mut [u8], uv: &mut [u8]) {
    for (((c0, c1), (dy0, dy1)), duv) in s0
        .chunks_exact(8)
        .zip(s1.chunks_exact(8))
        .zip(y0.chunks_exact_mut(2).zip(y1.chunks_exact_mut(2)))
        .zip(uv.chunks_exact_mut(2))
    {
        let (b00, g00, r00) = (c0[0] as i32, c0[1] as i32, c0[2] as i32);
        let (b01, g01, r01) = (c0[4] as i32, c0[5] as i32, c0[6] as i32);
        let (b10, g10, r10) = (c1[0] as i32, c1[1] as i32, c1[2] as i32);
        let (b11, g11, r11) = (c1[4] as i32, c1[5] as i32, c1[6] as i32);

        // BT.709 limited-range luma
        dy0[0] = (((47 * r00 + 157 * g00 + 16 * b00 + 128) >> 8) + 16) as u8;
        dy0[1] = (((47 * r01 + 157 * g01 + 16 * b01 + 128) >> 8) + 16) as u8;
        dy1[0] = (((47 * r10 + 157 * g10 + 16 * b10 + 128) >> 8) + 16) as u8;
        dy1[1] = (((47 * r11 + 157 * g11 + 16 * b11 + 128) >> 8) + 16) as u8;

        // 2x2 averaged BT.709 limited-range chroma
        let b = (b00 + b01 + b10 + b11 + 2) >> 2;
        let g = (g00 + g01 + g10 + g11 + 2) >> 2;
        let r = (r00 + r01 + r10 + r11 + 2) >> 2;
        duv[0] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128) as u8;
        duv[1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_layers_validate_bounds_and_preserve_paint_order() {
        let base = PixelBuffer::solid(4, 4, 0x112233).unwrap();
        let red = PixelBuffer::solid(2, 2, 0xff0000).unwrap();
        let blue = PixelBuffer::solid(1, 1, 0xff).unwrap();
        let frame = PixelBuffer::opaque_layers(vec![
            (base.clone(), 0, 0),
            (red.clone(), 2, 2),
            (blue, 3, 3),
        ])
        .unwrap();
        assert_eq!(&frame.bgra()[..4], &[0x33, 0x22, 0x11, 255]);
        assert_eq!(&frame.bgra()[40..44], &[0, 0, 255, 255]);
        assert_eq!(&frame.bgra()[60..64], &[255, 0, 0, 255]);
        assert!(PixelBuffer::opaque_layers(vec![(base.clone(), 0, 0), (red, 3, 2)]).is_none());
        let alpha = PixelBuffer::new_bgra(1, 1, vec![0; 4]).unwrap();
        assert!(PixelBuffer::opaque_layers(vec![(base, 0, 0), (alpha, 0, 0)]).is_none());
    }

    #[test]
    fn preview_overwrite_reuses_storage_without_publishing_old_pixels() {
        let pool = BytesPool::new(2);
        let old = vec![0xff; 64];
        let ptr = old.as_ptr();
        pool.recycle(old);
        let mut bytes = pool.take_empty(48);
        assert_eq!(bytes.as_ptr(), ptr);
        assert!(bytes.is_empty());
        bytes.extend_from_slice(&[0x22; 48]);
        assert_eq!(bytes, [0x22; 48]);
        pool.recycle(bytes);
        let bigger = pool.take_empty(128);
        assert!(bigger.is_empty());
        assert!(bigger.capacity() >= 128);
    }

    #[test]
    fn nv12_cpu_roundtrip_and_pool_recycle() {
        let pool = BytesPool::new(2);
        let src = PixelBuffer::solid(16, 16, 0x20B060).unwrap();
        let nv12 = src.to_nv12(16, 16);
        let mut pooled = pool.take(nv12.len());
        pooled.copy_from_slice(&nv12);
        let frame = PixelBuffer::new_nv12_cpu(
            16,
            16,
            16,
            16 * 16,
            pooled,
            ColorMatrix::Bt709,
            false,
            Some(Arc::clone(&pool)),
        )
        .unwrap();
        assert!(frame.is_planar());
        let bgra = frame.bgra();
        assert!(bgra[0].abs_diff(0x60) <= 3);
        assert!(bgra[1].abs_diff(0xB0) <= 3);
        assert!(bgra[2].abs_diff(0x20) <= 3);
        assert_eq!(bgra[3], 255);
        drop(frame);
        // Buffer must have been returned to the pool.
        assert_eq!(pool.entries.lock().len(), 1);
    }
}
