//! D3D11 video processing for Media Foundation encoders with GPU-resident input and surface pooling.
//!
//! Shares `Arc<D3dStudioDevice>` with `D3dCompositor` so composited GPU `BGRA8` frames convert
//! directly to `NV12` on the GPU via `ID3D11VideoProcessor` with zero CPU uploads, zero NV12
//! readbacks, and zero per-frame texture or view allocations.

use super::cv::{PixelBacking, PixelBuffer};
use super::d3d_device::D3dStudioDevice;
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaBuffer, IMFTransform, MF_SA_D3D11_AWARE,
    MFCreateDXGISurfaceBuffer, MFT_ENUM_ADAPTER_LUID, MFT_MESSAGE_SET_D3D_MANAGER,
};
use windows::core::{IUnknown, Interface};

const MAX_NV12_POOL_SLOTS: usize = 12;
const MAX_INPUT_VIEW_CACHE: usize = 16;

struct Nv12OutputSlot {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    idle_refs: u32,
}

pub(super) struct GpuConverter {
    studio: Arc<D3dStudioDevice>,
    video: ID3D11VideoDevice,
    processing: ID3D11VideoContext,
    formats: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// Fallback upload texture + view used only when a CPU-backed frame is fed directly.
    cpu_input: ID3D11Texture2D,
    cpu_input_view: ID3D11VideoProcessorInputView,
    /// Cached `ID3D11VideoProcessorInputView`s keyed by pooled GPU BGRA `ID3D11Texture2D` pointer.
    gpu_input_views: HashMap<usize, ID3D11VideoProcessorInputView>,
    /// Reusable NV12 output surfaces; slots are reused only once Media Foundation releases them.
    nv12_pool: Vec<Nv12OutputSlot>,
    output_desc: D3D11_TEXTURE2D_DESC,
    cached: Option<(u64, IMFMediaBuffer)>,
    logged_active: bool,
}

impl GpuConverter {
    pub(super) fn open(
        mft: &IMFTransform,
        activation: &IMFActivate,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self> {
        // SAFETY: All D3D11 video interfaces come from the shared studio device matching
        // the hardware encoder's adapter LUID. Immediate context operations are serialized
        // by both `ID3D11Multithread` and `studio.lock_context()`.
        unsafe {
            ensure!(
                mft.GetAttributes()?.GetUINT32(&MF_SA_D3D11_AWARE)? != 0,
                "MFT lacks DXGI input"
            );
            let attrs: IMFAttributes = activation.cast()?;
            let luid = attrs.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok();
            let studio = D3dStudioDevice::for_luid(luid)?;
            let device = studio.device();
            let context = studio.context();

            let video: ID3D11VideoDevice = device.cast()?;
            let processing: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps.max(1), Denominator: 1 };
            let formats = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: width,
                InputHeight: height,
                OutputWidth: width,
                OutputHeight: height,
                InputFrameRate: rate,
                OutputFrameRate: rate,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            })?;
            let processor = video
                .CreateVideoProcessor(&formats, 0)
                .context("CreateVideoProcessor")?;
            {
                let _lock = studio.lock_context();
                processing.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
                if let Ok(colors) = processing.cast::<ID3D11VideoContext1>() {
                    colors.VideoProcessorSetStreamColorSpace1(
                        &processor,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    colors.VideoProcessorSetOutputColorSpace1(
                        &processor,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                }
            }

            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let cpu_input = texture.context("missing BGRA upload texture")?;
            let cpu_input_view = create_input_view(&video, &formats, &cpu_input)?;

            let output_desc = D3D11_TEXTURE2D_DESC {
                Format: DXGI_FORMAT_NV12,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..desc
            };

            mft.ProcessMessage(
                MFT_MESSAGE_SET_D3D_MANAGER,
                studio.dxgi_manager().as_raw() as usize,
            )
            .context("attach shared IMFDXGIDeviceManager")?;

            Ok(Self {
                studio,
                video,
                processing,
                formats,
                processor,
                cpu_input,
                cpu_input_view,
                gpu_input_views: HashMap::new(),
                nv12_pool: Vec::with_capacity(4),
                output_desc,
                cached: None,
                logged_active: false,
            })
        }
    }

    pub(super) fn convert(&mut self, frame: &PixelBuffer) -> Result<IMFMediaBuffer> {
        ensure!(!self.studio.is_device_removed(), "D3D11 device removed");
        let w = self.output_desc.Width as usize;
        let h = self.output_desc.Height as usize;
        ensure!(
            (frame.width(), frame.height()) == (w, h),
            "input requires scaling ({}x{} != {w}x{h})",
            frame.width(),
            frame.height()
        );
        if let Some((id, buffer)) = &self.cached
            && *id == frame.id()
        {
            return Ok(buffer.clone());
        }
        // Release our cache reference to the previous NV12 surface before probing the pool.
        self.cached = None;

        // SAFETY: All COM views/textures belong to `self.studio` and context access is serialized.
        unsafe {
            // Fast path: GPU-resident BGRA texture on the exact same D3D11 device -> ZERO CPU upload!
            let (input_view, gpu_direct) = if let Some(gpu_tex) = frame.gpu_bgra()
                && gpu_tex.device().same_device(&self.studio)
            {
                let key = gpu_tex.texture().as_raw() as usize;
                if self.gpu_input_views.len() >= MAX_INPUT_VIEW_CACHE
                    && !self.gpu_input_views.contains_key(&key)
                {
                    self.gpu_input_views.clear();
                }
                let view = match self.gpu_input_views.entry(key) {
                    std::collections::hash_map::Entry::Occupied(e) => e.get().clone(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let v = create_input_view(&self.video, &self.formats, gpu_tex.texture())?;
                        e.insert(v.clone());
                        v
                    }
                };
                (view, true)
            } else {
                // CPU fallback path (e.g. standalone encoder test or CPU compositor fallback).
                let _lock = self.studio.lock_context();
                let ctx = self.studio.context();
                let upload = |src: &PixelBuffer, x: usize, y: usize| -> Result<()> {
                    let stride = u32::try_from(src.stride())?;
                    ensure!(
                        src.stride() >= src.width() * 4
                            && src.bgra().len() >= src.stride() * src.height()
                    );
                    ensure!(x + src.width() <= w && y + src.height() <= h);
                    let rect = D3D11_BOX {
                        left: x as u32,
                        top: y as u32,
                        front: 0,
                        right: (x + src.width()) as u32,
                        bottom: (y + src.height()) as u32,
                        back: 1,
                    };
                    ctx.UpdateSubresource(
                        &self.cpu_input,
                        0,
                        Some(&rect),
                        src.bgra().as_ptr().cast(),
                        stride,
                        0,
                    );
                    Ok(())
                };
                match frame.backing() {
                    PixelBacking::OpaqueLayers(layers) => {
                        for (src, x, y) in layers {
                            upload(src, *x, *y)?;
                        }
                    }
                    _ => upload(frame, 0, 0)?,
                }
                (self.cpu_input_view.clone(), false)
            };

            let (output_tex, output_view) = self.acquire_nv12_output()?;

            {
                let _lock = self.studio.lock_context();
                let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    pInputSurface: ManuallyDrop::new(Some(input_view)),
                    ..Default::default()
                };
                let result = self.processing.VideoProcessorBlt(
                    &self.processor,
                    &output_view,
                    0,
                    std::slice::from_ref(&stream),
                );
                ManuallyDrop::drop(&mut stream.pInputSurface);
                result?;
            }

            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &output_tex, 0, false)?;
            buffer.SetCurrentLength((w * h * 3 / 2) as u32)?;
            if !self.logged_active {
                self.logged_active = true;
                log::info!(
                    "D3D11 BGRA -> NV12 active on {} (zero_copy_gpu_input={gpu_direct})",
                    self.studio.adapter_name()
                );
            }
            self.cached = Some((frame.id(), buffer.clone()));
            Ok(buffer)
        }
    }

    unsafe fn acquire_nv12_output(
        &mut self,
    ) -> Result<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)> {
        // SAFETY: Reuse a pooled NV12 surface only when its COM refcount matches `idle_refs`
        // (proving Media Foundation / NVENC has finished reading and released all references).
        unsafe {
            for slot in &self.nv12_pool {
                if com_refcount(&slot.texture) == slot.idle_refs {
                    return Ok((slot.texture.clone(), slot.view.clone()));
                }
            }
            let mut output = None;
            self.studio
                .device()
                .CreateTexture2D(&self.output_desc, None, Some(&mut output))?;
            let texture = output.context("missing NV12 surface")?;
            let mut view = None;
            self.video
                .CreateVideoProcessorOutputView(
                    &texture,
                    &self.formats,
                    &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                    Some(&mut view),
                )
                .context("CreateVideoProcessorOutputView")?;
            let view = view.context("missing NV12 output view")?;
            let idle_refs = com_refcount(&texture);
            let pair = (texture.clone(), view.clone());
            if self.nv12_pool.len() < MAX_NV12_POOL_SLOTS {
                self.nv12_pool.push(Nv12OutputSlot { texture, view, idle_refs });
            }
            Ok(pair)
        }
    }
}

unsafe fn create_input_view(
    video: &ID3D11VideoDevice,
    formats: &ID3D11VideoProcessorEnumerator,
    texture: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorInputView> {
    // SAFETY: Caller passes valid D3D11 video interfaces from the same device.
    unsafe {
        let mut view = None;
        video
            .CreateVideoProcessorInputView(
                texture,
                formats,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )
            .context("CreateVideoProcessorInputView")?;
        view.context("missing input view")
    }
}

/// Queries the current COM reference count of a D3D11 texture without altering its net count.
unsafe fn com_refcount(texture: &ID3D11Texture2D) -> u32 {
    // SAFETY: `AddRef` followed immediately by `Release` returns the exact existing refcount.
    unsafe {
        let unk: IUnknown = texture.cast().expect("ID3D11Texture2D implements IUnknown");
        let raw = unk.as_raw();
        let _ = (unk.vtable().AddRef)(raw);
        let count = (unk.vtable().Release)(raw);
        // Subtract 1 for our temporary `unk` clone dropped at scope exit.
        count.saturating_sub(1)
    }
}
