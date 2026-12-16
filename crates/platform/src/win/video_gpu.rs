//! D3D11 video processing for Media Foundation encoders. No NV12 readback.
use super::cv::PixelBuffer;
use anyhow::{Context, Result, ensure};
use std::mem::ManuallyDrop;
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{
        Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
        Direct3D11::*,
        Dxgi::{Common::*, CreateDXGIFactory1, IDXGIFactory1},
    },
    Media::MediaFoundation::*,
};
use windows::core::Interface;

pub(super) struct GpuConverter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    processing: ID3D11VideoContext,
    formats: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    _manager: IMFDXGIDeviceManager,
    input: ID3D11Texture2D,
    view: ID3D11VideoProcessorInputView,
    output_desc: D3D11_TEXTURE2D_DESC,
    cached: Option<(u64, IMFMediaBuffer)>,
}

impl GpuConverter {
    pub(super) fn open(
        mft: &IMFTransform,
        activation: &IMFActivate,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self> {
        // SAFETY: all interfaces come from the selected adapter. The device manager
        // remains alive for the entire streaming session. Protect the immediate
        // context because the encoder also has its own worker threads.
        unsafe {
            ensure!(
                mft.GetAttributes()?.GetUINT32(&MF_SA_D3D11_AWARE)? != 0,
                "MFT lacks DXGI input"
            );
            let attrs: IMFAttributes = activation.cast()?;
            let luid = attrs.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok();
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut index = 0;
            let adapter = loop {
                let candidate = factory.EnumAdapters1(index)?;
                let desc = candidate.GetDesc1()?;
                let id = (desc.AdapterLuid.HighPart as u64) << 32 | desc.AdapterLuid.LowPart as u64;
                if luid == Some(id) || (luid.is_none() && index == 0) {
                    break candidate;
                }
                index += 1;
            };
            let mut dev = None;
            let mut ctx = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .context("D3D device")?;
            let device = dev.context("missing D3D11 device")?;
            let context = ctx.context("missing D3D11 context")?;
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let video: ID3D11VideoDevice = device.cast()?;
            let processing: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            };
            let formats =
                video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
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
                .context("processor")?;
            processing.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let colors: ID3D11VideoContext1 = processing.cast()?;
            colors.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            colors.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            let mut texture = None;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let input = texture.context("missing BGRA texture")?;
            let mut view = None;
            video
                .CreateVideoProcessorInputView(
                    &input,
                    &formats,
                    &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                    Some(&mut view),
                )
                .context("video processor view")?;
            let view = view.context("missing input view")?;
            let output_desc = D3D11_TEXTURE2D_DESC {
                Format: DXGI_FORMAT_NV12,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..desc
            };
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context("missing DXGI manager")?;
            manager
                .ResetDevice(&device, token)
                .context("reset manager")?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .context("attach manager")?;
            Ok(Self {
                device,
                context,
                video,
                processing,
                formats,
                processor,
                _manager: manager,
                input,
                view,
                output_desc,
                cached: None,
            })
        }
    }

    pub(super) fn convert(&mut self, frame: &PixelBuffer) -> Result<IMFMediaBuffer> {
        let w = self.output_desc.Width as usize;
        let h = self.output_desc.Height as usize;
        ensure!(
            (frame.width(), frame.height()) == (w, h),
            "input requires scaling"
        );
        if let Some((id, buffer)) = &self.cached
            && *id == frame.id()
        {
            return Ok(buffer.clone());
        }
        // SAFETY: source pitch and backing size checked above. Each changed frame
        // gets a fresh output texture so queued MFT samples cannot be overwritten.
        unsafe {
            let mut output = None;
            self.device
                .CreateTexture2D(&self.output_desc, None, Some(&mut output))?;
            let output = output.context("missing NV12 surface")?;
            let mut view = None;
            self.video
                .CreateVideoProcessorOutputView(
                    &output,
                    &self.formats,
                    &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                    Some(&mut view),
                )
                .context("video processor view")?;
            let view = view.context("missing output view")?;
            // Write each opaque rectangle directly into the same GPU texture in
            // paint order. No full-canvas BGRA copy on the CPU for overlays.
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
                self.context.UpdateSubresource(
                    &self.input,
                    0,
                    Some(&rect),
                    src.bgra().as_ptr().cast(),
                    stride,
                    0,
                );
                Ok(())
            };
            if frame.is_layered() {
                for (src, x, y) in &frame.0.layers {
                    upload(src, *x, *y)?;
                }
            } else {
                upload(frame, 0, 0)?;
            }
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.view.clone())),
                ..Default::default()
            };
            let result = self.processing.VideoProcessorBlt(
                &self.processor,
                &view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &output, 0, false)?;
            buffer.SetCurrentLength((w * h * 3 / 2) as u32)?;
            if self.cached.is_none() {
                log::info!("D3D11 BGRA to NV12 conversion active (DXGI surface input)");
            }
            self.cached = Some((frame.id(), buffer.clone()));
            Ok(buffer)
        }
    }
}
