//! Windows Media Foundation camera capture, video file decoding, and H.264 video encoding.

use super::aac::ensure_mf;
use super::cv::{BytesPool, ColorMatrix, GpuTexturePool, PixelBuffer};
use super::d3d_device::{self, D3dStudioDevice};
use super::video_gpu::GpuConverter;
use anyhow::{Result, bail};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264EncoderMFT, ICodecAPI, IMF2DBuffer, IMFActivate, IMFAttributes, IMFDXGIBuffer,
    IMFMediaEventGenerator, IMFMediaSource, IMFSourceReader, IMFTransform,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformDrainComplete, METransformHaveOutput,
    METransformNeedInput, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_E_NO_EVENTS_AVAILABLE,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateSourceReaderFromMediaSource, MFCreateSourceReaderFromURL,
    MFEnumDeviceSources, MFMediaType_Audio, MFMediaType_Video, MFNominalRange_0_255,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
    MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT2020_10, MFVideoTransferMatrix_BT2020_12,
    eAVEncH264VProfile_Base, eAVEncH264VProfile_High, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{GUID, Interface, PCWSTR};

// CodecAPI GUIDs for H.264/HEVC encoder tuning (rate control, bitrate, quality, GOP, force IDR, low-latency, zero B-frames).
const CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE: GUID = GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);
const CODECAPI_AVENC_COMMON_MEAN_BIT_RATE: GUID = GUID::from_u128(0xf7222374_2144_4815_b550_a37f8e12ee52);
const CODECAPI_AVENC_COMMON_MAX_BIT_RATE: GUID = GUID::from_u128(0x9651eae4_39b9_4ebf_85ef_d7f444ec7465);
const CODECAPI_AVENC_COMMON_QUALITY: GUID = GUID::from_u128(0xfcbf57a3_7ea5_4b0c_9644_69b40c39c391);
const CODECAPI_AVENC_MPV_GOP_SIZE: GUID = GUID::from_u128(0x95f31b26_95a4_41aa_9303_246a7fc6eef1);
const CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME: GUID = GUID::from_u128(0x398c1b98_8353_475a_9ef2_8f265d260345);
const CODECAPI_AVENC_COMMON_LOW_LATENCY: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
const CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT: GUID = GUID::from_u128(0x8d390aac_dc5c_4200_b57f_814d04babab2);

// eAVEncCommonRateControlMode enum values.
const RATE_CONTROL_CBR: u32 = 0;
const RATE_CONTROL_PEAK_CONSTRAINED_VBR: u32 = 1;
const RATE_CONTROL_QUALITY: u32 = 3;

/// Video codec supported by Windows Media Foundation hardware discovery and encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    fn mf_subtype(self) -> GUID {
        match self {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::Hevc => MFVideoFormat_HEVC,
            VideoCodec::Av1 => MFVideoFormat_AV1,
        }
    }
}

/// Rate control strategy passed to the Media Foundation video encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderRateControl {
    /// Constant bitrate (standard for live RTMP streaming).
    Cbr,
    /// Peak-constrained variable / average bitrate.
    Vbr,
    /// Constant quality (CQP/Quality mode, ideal for high-detail local recording).
    Quality,
}

/// Discovered Windows Media Foundation hardware video encoder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareEncoderInfo {
    pub codec: VideoCodec,
    pub name: String,
    pub adapter_luid: Option<u64>,
}

/// Enumerates hardware video encoders installed on this Windows system via `MFTEnumEx`.
pub fn list_hardware_encoders(codec: VideoCodec) -> Vec<HardwareEncoderInfo> {
    if !ensure_mf() {
        return Vec::new();
    }
    // SAFETY: Standard Media Foundation hardware MFT enumeration with proper `CoTaskMemFree`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let out_reg = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: codec.mf_subtype(),
        };
        let mut raw_acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        if MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&out_reg),
            &mut raw_acts,
            &mut count,
        )
        .is_err()
            || raw_acts.is_null()
            || count == 0
        {
            return Vec::new();
        }
        let slice = std::slice::from_raw_parts_mut(raw_acts, count as usize);
        let mut out = Vec::with_capacity(count as usize);
        for slot in slice.iter_mut() {
            let Some(act) = slot.take() else { continue };
            let Ok(attrs) = act.cast::<IMFAttributes>() else { continue };
            let name = attr_string(&attrs, &MFT_FRIENDLY_NAME_Attribute)
                .unwrap_or_else(|| format!("Hardware {codec:?} MFT"));
            let adapter_luid = attrs.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok();
            out.push(HardwareEncoderInfo { codec, name, adapter_luid });
        }
        CoTaskMemFree(Some(raw_acts.cast()));
        out.sort_by_key(|info| encoder_vendor_rank(&info.name));
        out
    }
}

fn encoder_vendor_rank(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower.contains("nvidia") || lower.contains("nvenc") {
        0
    } else if lower.contains("amd") || lower.contains("amf") {
        1
    } else if lower.contains("intel") || lower.contains("quick sync") {
        2
    } else {
        3
    }
}

/// Returns true if a real Media Foundation hardware HEVC (H.265) encoder MFT is available.
pub fn has_hardware_hevc() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| !list_hardware_encoders(VideoCodec::Hevc).is_empty())
}

/// Returns true if a real Media Foundation hardware AV1 encoder MFT is available.
pub fn has_hardware_av1() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| !list_hardware_encoders(VideoCodec::Av1).is_empty())
}

#[derive(Clone, Debug)]
pub struct CameraDesc {
    pub id: String,
    pub name: String,
}

fn pack_u64(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

unsafe fn attr_string(attrs: &IMFAttributes, key: &GUID) -> Option<String> {
    // SAFETY: Caller passes a valid `IMFAttributes` COM pointer.
    unsafe {
        let mut pwstr = windows::core::PWSTR::null();
        let mut len = 0u32;
        attrs.GetAllocatedString(key, &mut pwstr, &mut len).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast()));
        s
    }
}

/// Lists all active video capture cameras via Windows Media Foundation.
pub fn list_cameras() -> Vec<CameraDesc> {
    if !ensure_mf() {
        return Vec::new();
    }
    // SAFETY: Standard Media Foundation device enumeration with cleanup of returned array.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut attrs: Option<IMFAttributes> = None;
        if MFCreateAttributes(&mut attrs, 1).is_err() {
            return Vec::new();
        }
        let Some(attrs) = attrs else { return Vec::new() };
        if attrs
            .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .is_err()
        {
            return Vec::new();
        }
        let mut raw_devices: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        if MFEnumDeviceSources(&attrs, &mut raw_devices, &mut count).is_err() || raw_devices.is_null() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(count as usize);
        let slice = std::slice::from_raw_parts_mut(raw_devices, count as usize);
        for slot in slice.iter_mut() {
            if let Some(dev) = slot.take() {
                if let Ok(a) = dev.cast::<IMFAttributes>() {
                    let name = attr_string(&a, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_default();
                    let id = attr_string(&a, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
                        .unwrap_or_else(|| name.clone());
                    if !id.is_empty() {
                        out.push(CameraDesc { id, name: if name.is_empty() { "Camera".into() } else { name } });
                    }
                }
            }
        }
        CoTaskMemFree(Some(raw_devices.cast()));
        out
    }
}

/// Reads live NV12 (preferred) or RGB32 frames from a Windows camera via `IMFSourceReader`.
pub struct CameraReader {
    reader: IMFSourceReader,
    width: usize,
    height: usize,
    buf_height: usize,
    stride: isize,
    is_nv12: bool,
    matrix: ColorMatrix,
    full_range: bool,
    bytes_pool: Arc<BytesPool>,
}

impl CameraReader {
    pub fn open(device_id: &str) -> Result<Self> {
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        // SAFETY: Enumerates cameras, activates matching device, and creates an NV12/RGB32 SourceReader.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| anyhow::anyhow!("MFCreateAttributes returned None"))?;
            attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;

            let mut raw_devices: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFEnumDeviceSources(&attrs, &mut raw_devices, &mut count)?;
            let slice = if raw_devices.is_null() {
                &mut []
            } else {
                std::slice::from_raw_parts_mut(raw_devices, count as usize)
            };

            let mut chosen: Option<IMFActivate> = None;
            for slot in slice.iter_mut() {
                if let Some(dev) = slot.take() {
                    let matches = if device_id.is_empty() {
                        chosen.is_none()
                    } else if let Ok(a) = dev.cast::<IMFAttributes>() {
                        attr_string(&a, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
                            .is_some_and(|s| s == device_id)
                            || attr_string(&a, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
                                .is_some_and(|s| s == device_id)
                    } else {
                        false
                    };
                    if matches && chosen.is_none() {
                        chosen = Some(dev);
                    }
                }
            }
            if !raw_devices.is_null() {
                CoTaskMemFree(Some(raw_devices.cast()));
            }
            let Some(activate) = chosen else {
                bail!("Camera not found: {device_id}");
            };
            let source: IMFMediaSource = activate.ActivateObject()?;
            let mut reader_attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut reader_attrs, 1)?;
            if let Some(ra) = &reader_attrs {
                let _ = ra.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
            }
            let reader = MFCreateSourceReaderFromMediaSource(&source, reader_attrs.as_ref())?;

            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            // Prefer NV12 so YUV->RGB runs on GPU with 2.67x less memory bandwidth.
            let mut is_nv12 = false;
            if d3d_device::gpu_acceleration_enabled() {
                let nv12_type = MFCreateMediaType()?;
                nv12_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                nv12_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
                if reader.SetCurrentMediaType(stream, None, &nv12_type).is_ok() {
                    is_nv12 = true;
                }
            }
            if !is_nv12 {
                let out_type = MFCreateMediaType()?;
                out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                reader.SetCurrentMediaType(stream, None, &out_type)?;
            }

            let actual = reader.GetCurrentMediaType(stream)?;
            let meta = parse_video_type_meta(&actual, is_nv12)?;
            Ok(Self {
                reader,
                width: meta.width,
                height: meta.height,
                buf_height: meta.buf_height,
                stride: meta.stride as isize,
                is_nv12,
                matrix: meta.matrix,
                full_range: meta.full_range,
                bytes_pool: BytesPool::new(4),
            })
        }
    }

    pub fn read_frame(&mut self) -> Result<Option<PixelBuffer>> {
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        // SAFETY: Reads next video sample from the SourceReader into a pooled NV12 or BGRA buffer.
        unsafe {
            let mut flags = 0u32;
            let mut sample = None;
            self.reader.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )?;
            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0
                && let Ok(actual) = self.reader.GetCurrentMediaType(stream)
                && let Ok(meta) = parse_video_type_meta(&actual, self.is_nv12)
            {
                self.width = meta.width;
                self.height = meta.height;
                self.buf_height = meta.buf_height;
                self.stride = meta.stride as isize;
                self.matrix = meta.matrix;
                self.full_range = meta.full_range;
            }
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(None);
            }
            let Some(sample) = sample else { return Ok(None) };
            let buf = sample.ConvertToContiguousBuffer()?;
            let frame = if self.is_nv12 {
                read_cpu_nv12_buffer(
                    &buf,
                    self.width,
                    self.height,
                    self.buf_height,
                    self.stride.unsigned_abs().max(self.width),
                    self.matrix,
                    self.full_range,
                    &self.bytes_pool,
                )
            } else {
                read_cpu_rgb32_buffer(&buf, self.width, self.height, self.stride, &self.bytes_pool)
            };
            Ok(frame)
        }
    }
}

struct VideoTypeMeta {
    width: usize,
    height: usize,
    buf_height: usize,
    stride: i32,
    matrix: ColorMatrix,
    full_range: bool,
}

unsafe fn parse_video_type_meta(
    mt: &windows::Win32::Media::MediaFoundation::IMFMediaType,
    is_nv12: bool,
) -> Result<VideoTypeMeta> {
    // SAFETY: Caller passes a valid Media Foundation video media type.
    unsafe {
        let packed = mt.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let buf_w = ((packed >> 32) as u32).max(2) as usize;
        let buf_h = ((packed & 0xFFFF_FFFF) as u32).max(2) as usize;

        let mut width = buf_w;
        let mut height = buf_h;
        let mut aperture = [0u8; 16];
        let mut blob_size = 0u32;
        if mt
            .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut aperture, Some(&mut blob_size))
            .is_ok()
            && blob_size == 16
        {
            let cx = i32::from_le_bytes(aperture[8..12].try_into().unwrap());
            let cy = i32::from_le_bytes(aperture[12..16].try_into().unwrap());
            if cx >= 2 && (cx as usize) <= buf_w && cy >= 2 && (cy as usize) <= buf_h {
                width = cx as usize;
                height = cy as usize;
            }
        }
        let default_stride = if is_nv12 { buf_w as i32 } else { (buf_w * 4) as i32 };
        let stride = mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .ok()
            .filter(|&s| s != 0)
            .unwrap_or(default_stride);

        let matrix = match mt.GetUINT32(&MF_MT_YUV_MATRIX).ok() {
            Some(v) if v == MFVideoTransferMatrix_BT601.0 as u32 => ColorMatrix::Bt601,
            Some(v)
                if v == MFVideoTransferMatrix_BT2020_10.0 as u32
                    || v == MFVideoTransferMatrix_BT2020_12.0 as u32 =>
            {
                ColorMatrix::Bt2020
            }
            Some(_) => ColorMatrix::Bt709,
            None => {
                if height >= 720 { ColorMatrix::Bt709 } else { ColorMatrix::Bt601 }
            }
        };
        let full_range = mt
            .GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE)
            .ok()
            .is_some_and(|v| v == MFNominalRange_0_255.0 as u32);
        Ok(VideoTypeMeta { width, height, buf_height: buf_h, stride, matrix, full_range })
    }
}

unsafe fn read_cpu_nv12_buffer(
    buf: &windows::Win32::Media::MediaFoundation::IMFMediaBuffer,
    width: usize,
    height: usize,
    buf_height: usize,
    fallback_stride: usize,
    matrix: ColorMatrix,
    full_range: bool,
    pool: &Arc<BytesPool>,
) -> Option<PixelBuffer> {
    // SAFETY: Locks either `IMF2DBuffer` or contiguous `IMFMediaBuffer` and copies Y+UV planes
    // into a recycled pooled buffer before unlocking.
    unsafe {
        let uv_h = height.div_ceil(2);
        let dst_stride = width;
        let dst_uv_off = dst_stride * height;
        let total_dst = dst_uv_off + dst_stride * uv_h;

        if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
            let mut ptr = std::ptr::null_mut();
            let mut pitch = 0i32;
            if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok() {
                let frame = if !ptr.is_null() && pitch > 0 && (pitch as usize) >= width {
                    let src_stride = pitch as usize;
                    let cur_len = buf.GetCurrentLength().unwrap_or(0) as usize;
                    let uv_rows = if cur_len == 0
                        || cur_len >= src_stride.saturating_mul(buf_height + uv_h)
                    {
                        buf_height
                    } else {
                        height
                    };
                    let mut dst = pool.take(total_dst);
                    if src_stride == dst_stride {
                        std::ptr::copy_nonoverlapping(ptr, dst.as_mut_ptr(), dst_stride * height);
                        std::ptr::copy_nonoverlapping(
                            ptr.add(src_stride * uv_rows),
                            dst.as_mut_ptr().add(dst_uv_off),
                            dst_stride * uv_h,
                        );
                    } else {
                        for row in 0..height {
                            std::ptr::copy_nonoverlapping(
                                ptr.add(row * src_stride),
                                dst.as_mut_ptr().add(row * dst_stride),
                                width,
                            );
                        }
                        let src_uv = ptr.add(src_stride * uv_rows);
                        for row in 0..uv_h {
                            std::ptr::copy_nonoverlapping(
                                src_uv.add(row * src_stride),
                                dst.as_mut_ptr().add(dst_uv_off + row * dst_stride),
                                width,
                            );
                        }
                    }
                    PixelBuffer::new_nv12_cpu(
                        width,
                        height,
                        dst_stride,
                        dst_uv_off,
                        dst,
                        matrix,
                        full_range,
                        Some(Arc::clone(pool)),
                    )
                } else {
                    None
                };
                let _ = buf2d.Unlock2D();
                if frame.is_some() {
                    return frame;
                }
            }
        }

        let mut ptr = std::ptr::null_mut();
        let mut cur_len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut cur_len)).ok()?;
        let src_stride = fallback_stride.max(width);
        let uv_rows = if (cur_len as usize) >= src_stride.saturating_mul(buf_height + uv_h) {
            buf_height
        } else {
            height
        };
        let min_len = src_stride.saturating_mul(uv_rows + uv_h);
        let frame = if !ptr.is_null() && (cur_len as usize) >= min_len {
            let mut dst = pool.take(total_dst);
            if src_stride == dst_stride {
                std::ptr::copy_nonoverlapping(ptr, dst.as_mut_ptr(), dst_stride * height);
                std::ptr::copy_nonoverlapping(
                    ptr.add(src_stride * uv_rows),
                    dst.as_mut_ptr().add(dst_uv_off),
                    dst_stride * uv_h,
                );
            } else {
                for row in 0..height {
                    std::ptr::copy_nonoverlapping(
                        ptr.add(row * src_stride),
                        dst.as_mut_ptr().add(row * dst_stride),
                        width,
                    );
                }
                let src_uv = ptr.add(src_stride * uv_rows);
                for row in 0..uv_h {
                    std::ptr::copy_nonoverlapping(
                        src_uv.add(row * src_stride),
                        dst.as_mut_ptr().add(dst_uv_off + row * dst_stride),
                        width,
                    );
                }
            }
            PixelBuffer::new_nv12_cpu(
                width,
                height,
                dst_stride,
                dst_uv_off,
                dst,
                matrix,
                full_range,
                Some(Arc::clone(pool)),
            )
        } else {
            None
        };
        let _ = buf.Unlock();
        frame
    }
}

unsafe fn read_cpu_rgb32_buffer(
    buf: &windows::Win32::Media::MediaFoundation::IMFMediaBuffer,
    width: usize,
    height: usize,
    stride: isize,
    pool: &Arc<BytesPool>,
) -> Option<PixelBuffer> {
    // SAFETY: Locks contiguous RGB32 buffer, copies top-down BGRA with opaque alpha into pooled Vec.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let mut cur_len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut cur_len)).ok()?;
        let row_bytes = width * 4;
        let src_stride = stride.unsigned_abs().max(row_bytes);
        let frame = if !ptr.is_null() && (cur_len as usize) >= src_stride * height {
            let mut pixels = pool.take(row_bytes * height);
            let dst_u32 = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u32>(), width * height);
            for y in 0..height {
                let sy = if stride >= 0 { y } else { height - 1 - y };
                let srow = std::slice::from_raw_parts(ptr.add(sy * src_stride).cast::<u32>(), width);
                let drow = &mut dst_u32[y * width..(y + 1) * width];
                for (d, &s) in drow.iter_mut().zip(srow.iter()) {
                    *d = s | 0xFF00_0000;
                }
            }
            PixelBuffer::new_bgra_pooled(width, height, pixels, true, Arc::clone(pool))
        } else {
            None
        };
        let _ = buf.Unlock();
        frame
    }
}

/// Decodes video + audio files (MP4/MOV/MKV/AVI/WMV) via Windows Media Foundation.
/// Uses DXVA hardware GPU decoding into pooled D3D11 NV12 textures when supported,
/// pooled CPU NV12 for software codecs (e.g. MJPEG AVI), and RGB32 only as a last resort.
pub struct VideoFileReader {
    reader: IMFSourceReader,
    studio: Option<Arc<D3dStudioDevice>>,
    nv12_gpu_pool: Arc<GpuTexturePool>,
    bytes_pool: Arc<BytesPool>,
    pub width: usize,
    pub height: usize,
    buf_height: usize,
    stride: i32,
    is_nv12: bool,
    jpeg: bool,
    matrix: ColorMatrix,
    full_range: bool,
    pub has_audio: bool,
    pub audio_channels: u32,
    pub audio_rate: u32,
    video_stream: u32,
    audio_stream: Option<u32>,
    logged_mode: bool,
}

pub enum DecodedMedia {
    Video { pts_secs: f64, frame: PixelBuffer },
    Audio { pts_secs: f64, samples: Vec<f32>, channels: u32, rate: u32 },
    Eof,
}

fn file_video_meta(mt: &windows::Win32::Media::MediaFoundation::IMFMediaType, nv12: bool, jpeg: bool) -> Result<VideoTypeMeta> {
    // SAFETY: the source reader owns a negotiated, valid media type.
    unsafe {
        let mut meta = parse_video_type_meta(mt, nv12)?;
        // MJPEG commonly carries full-range JPEG YCbCr. Its default matrix is
        // BT.601 even for HD frames. Preserve explicit decoder metadata.
        if jpeg && nv12 && mt.GetUINT32(&MF_MT_YUV_MATRIX).is_err() {
            meta.matrix = ColorMatrix::Bt601;
        }
        Ok(meta)
    }
}

impl VideoFileReader {
    pub fn open(path: &Path) -> Result<Self> {
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: Opens a Media Foundation SourceReader (DXVA GPU NV12 preferred, CPU NV12 / RGB32 fallback).
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            // Attempt 1: DXVA hardware decoding via shared studio D3D11 device + NV12 output.
            let studio = if d3d_device::gpu_acceleration_enabled() {
                D3dStudioDevice::shared().ok()
            } else {
                None
            };
            if let Some(ref studio_dev) = studio
                && let Ok(opened) = Self::open_with_mode(&wide, Some(Arc::clone(studio_dev)), true)
            {
                return Ok(opened);
            }
            // Attempt 2: CPU NV12 output (3.1 MB/frame for 1080p, zero CPU YUV->RGB conversion!).
            if let Ok(opened) = Self::open_with_mode(&wide, None, true) {
                return Ok(opened);
            }
            // Attempt 3: RGB32 fallback for unusual codecs.
            Self::open_with_mode(&wide, None, false)
        }
    }

    unsafe fn open_with_mode(
        wide: &[u16],
        studio: Option<Arc<D3dStudioDevice>>,
        prefer_nv12: bool,
    ) -> Result<Self> {
        // SAFETY: Caller ensures `wide` is null-terminated UTF-16 and COM/MF are initialized.
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2)?;
            if let Some(a) = &attrs {
                if let Some(ref dev) = studio {
                    let _ = a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, dev.dxgi_manager());
                    let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);
                } else {
                    let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
                }
            }
            let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), attrs.as_ref())?;

            // FIRST_* are selectors, not the stream IDs returned by ReadSample.
            // MP4 sources can expose audio before video or include other tracks.
            let mut video = None;
            let mut audio = None;
            for index in 0..128 {
                let Ok(ty) = reader.GetNativeMediaType(index, 0) else { break };
                let major = ty.GetGUID(&MF_MT_MAJOR_TYPE)?;
                if major == MFMediaType_Video && video.is_none() {
                    video = Some(index);
                } else if major == MFMediaType_Audio && audio.is_none() {
                    audio = Some(index);
                }
            }
            let Some(video_stream) = video else { bail!("No video stream") };
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(video_stream, true)?;

            let vtype = MFCreateMediaType()?;
            vtype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            vtype.SetGUID(
                &MF_MT_SUBTYPE,
                if prefer_nv12 { &MFVideoFormat_NV12 } else { &MFVideoFormat_RGB32 },
            )?;
            reader.SetCurrentMediaType(video_stream, None, &vtype)?;
            let actual_v = reader.GetCurrentMediaType(video_stream)?;
            let native = reader.GetNativeMediaType(video_stream, 0)?;
            let jpeg = native.GetGUID(&MF_MT_SUBTYPE).ok() == Some(
                windows::Win32::Media::MediaFoundation::MFVideoFormat_MJPG
            );
            let meta = file_video_meta(&actual_v, prefer_nv12, jpeg)?;

            let mut has_audio = false;
            let mut audio_channels = 2u32;
            let mut audio_rate = 48_000u32;
            if let Some(index) = audio
                && let Ok(atype) = MFCreateMediaType()
            {
                let _ = atype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
                let _ = atype.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
                if reader.SetCurrentMediaType(index, None, &atype).is_ok()
                    && let Ok(actual_a) = reader.GetCurrentMediaType(index)
                {
                    reader.SetStreamSelection(index, true)?;
                    has_audio = true;
                    audio_channels =
                        actual_a.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1);
                    audio_rate = actual_a
                        .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                        .unwrap_or(48_000)
                        .max(8000);
                }
            }

            Ok(Self {
                reader,
                studio,
                nv12_gpu_pool: GpuTexturePool::new(4),
                bytes_pool: BytesPool::new(4),
                width: meta.width,
                height: meta.height,
                buf_height: meta.buf_height,
                stride: meta.stride,
                is_nv12: prefer_nv12,
                jpeg,
                matrix: meta.matrix,
                full_range: meta.full_range,
                has_audio,
                audio_channels,
                audio_rate,
                video_stream,
                audio_stream: audio.filter(|_| has_audio),
                logged_mode: false,
            })
        }
    }

    pub fn video_dimensions(path: &Path) -> Option<(f32, f32)> {
        let r = Self::open(path).ok()?;
        Some((r.width as f32, r.height as f32))
    }

    pub fn next_sample(&mut self) -> Result<Option<DecodedMedia>> {
        // SAFETY: Reads next video or audio sample from MF_SOURCE_READER_ALL_STREAMS.
        unsafe {
            let mut stream_ix = 0u32;
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample = None;
            self.reader.ReadSample(
                MF_SOURCE_READER_ALL_STREAMS.0 as u32,
                0,
                Some(&mut stream_ix),
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )?;
            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0
                && stream_ix == self.video_stream
                && let Ok(actual_v) = self.reader.GetCurrentMediaType(self.video_stream)
                && let Ok(meta) = file_video_meta(&actual_v, self.is_nv12, self.jpeg)
            {
                self.width = meta.width;
                self.height = meta.height;
                self.buf_height = meta.buf_height;
                self.stride = meta.stride;
                self.matrix = meta.matrix;
                self.full_range = meta.full_range;
            }
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(Some(DecodedMedia::Eof));
            }
            let Some(sample) = sample else { return Ok(None) };
            let pts_secs = (timestamp.max(0) as f64) / 10_000_000.0;

            if stream_ix == self.video_stream {
                // Zero-CPU DXVA path: copy the decoded GPU NV12 slice into our own pooled
                // single-slice NV12 texture so DXVA's decode pool never starves.
                if self.is_nv12
                    && let Some(ref studio) = self.studio
                    && !studio.is_device_removed()
                    && let Ok(buf0) = sample.GetBufferByIndex(0)
                    && let Ok(dxgi_buf) = buf0.cast::<IMFDXGIBuffer>()
                {
                    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
                    if dxgi_buf.GetResource(&ID3D11Texture2D::IID, &mut raw).is_ok()
                        && !raw.is_null()
                    {
                        let src_tex = ID3D11Texture2D::from_raw(raw);
                        let subresource = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
                        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
                        src_tex.GetDesc(&mut src_desc);
                        if src_desc.Format == DXGI_FORMAT_NV12 {
                            let copy_w = (self.width as u32).min(src_desc.Width) & !1;
                            let copy_h = (self.height as u32).min(src_desc.Height) & !1;
                            if copy_w >= 2
                                && copy_h >= 2
                                && let Ok(dst) =
                                    self.nv12_gpu_pool.acquire_nv12_srv(studio, copy_w, copy_h)
                            {
                                let src_box = D3D11_BOX {
                                    left: 0,
                                    top: 0,
                                    front: 0,
                                    right: copy_w,
                                    bottom: copy_h,
                                    back: 1,
                                };
                                {
                                    let _lock = studio.lock_context();
                                    studio.context().CopySubresourceRegion(
                                        dst.texture(),
                                        0,
                                        0,
                                        0,
                                        0,
                                        &src_tex,
                                        subresource,
                                        Some(&src_box),
                                    );
                                }
                                if !self.logged_mode {
                                    self.logged_mode = true;
                                    log::info!(
                                        "VideoFileReader active: DXVA GPU NV12 ({}x{}, {:?}, full={})",
                                        copy_w,
                                        copy_h,
                                        self.matrix,
                                        self.full_range,
                                    );
                                }
                                let frame = PixelBuffer::new_gpu_nv12(
                                    dst,
                                    copy_w as usize,
                                    copy_h as usize,
                                    self.matrix,
                                    self.full_range,
                                );
                                return Ok(Some(DecodedMedia::Video { pts_secs, frame }));
                            }
                        }
                    }
                }

                // CPU NV12 or RGB32 fallback into pooled memory.
                let buf = sample.ConvertToContiguousBuffer()?;
                let frame = if self.is_nv12 {
                    if !self.logged_mode {
                        self.logged_mode = true;
                        log::info!(
                            "VideoFileReader active: pooled CPU NV12 ({}x{}, {:?}, full={})",
                            self.width,
                            self.height,
                            self.matrix,
                            self.full_range,
                        );
                    }
                    read_cpu_nv12_buffer(
                        &buf,
                        self.width,
                        self.height,
                        self.buf_height,
                        (self.stride.unsigned_abs() as usize).max(self.width),
                        self.matrix,
                        self.full_range,
                        &self.bytes_pool,
                    )
                } else {
                    if !self.logged_mode {
                        self.logged_mode = true;
                        log::info!(
                            "VideoFileReader active: pooled CPU RGB32 ({}x{})",
                            self.width,
                            self.height,
                        );
                    }
                    read_cpu_rgb32_buffer(
                        &buf,
                        self.width,
                        self.height,
                        self.stride as isize,
                        &self.bytes_pool,
                    )
                };
                return Ok(frame.map(|frame| DecodedMedia::Video { pts_secs, frame }));
            }

            if self.has_audio && Some(stream_ix) == self.audio_stream {
                let buf = sample.ConvertToContiguousBuffer()?;
                let mut ptr = std::ptr::null_mut();
                let mut cur_len = 0u32;
                buf.Lock(&mut ptr, None, Some(&mut cur_len))?;
                let out = if !ptr.is_null() && cur_len >= 4 {
                    let count = (cur_len as usize) / 4;
                    let slice = std::slice::from_raw_parts(ptr.cast::<f32>(), count);
                    Some(DecodedMedia::Audio {
                        pts_secs,
                        samples: slice.to_vec(),
                        channels: self.audio_channels,
                        rate: self.audio_rate,
                    })
                } else {
                    None
                };
                let _ = buf.Unlock();
                return Ok(out);
            }
            Ok(None)
        }
    }
}

/// Real H.264 / HEVC video encoder powered by Windows Media Foundation.
/// Prefers GPU hardware MFTs (NVIDIA NVENC, AMD AMF, Intel Quick Sync via `MFTEnumEx`)
/// and falls back cleanly to Microsoft's software H.264 MFT (`CLSID_MSH264EncoderMFT`).
/// Accepts DXGI D3D11 NV12 or CPU NV12 frames and outputs AVCC/HVCC NALUs + `avcC`/`hvcC` record.
pub struct H264Encoder {
    // Keep the activation alive until its asynchronous worker has been shut down.
    activation: Option<IMFActivate>,
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    provides_samples: bool,
    pending_inputs: usize,
    finished: bool,
    codec: VideoCodec,
    name: String,
    width: u32,
    height: u32,
    fps: u32,
    gpu: Option<GpuConverter>,
    nv12_buf: Vec<u8>,
    last_frame: Option<PixelBuffer>,
    avcc: Option<Vec<u8>>,
    vps: Option<Vec<u8>>,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

// SAFETY: Access to `H264Encoder` is serialized by mutex/ownership in `video_encoder.rs`.
unsafe impl Send for H264Encoder {}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        // SAFETY: Gracefully tears down MFT streaming session and releases GPU encoder slot.
        unsafe {
            let _ = self.finish();
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            // Release the hardware session before dropping the transform and event generator.
            if let Some(activation) = &self.activation {
                // NVENC can still be returning from its work-queue callback after
                // DrainComplete. Keep the transform alive through that last callback.
                if self.event_gen.is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                if let Err(error) = activation.ShutdownObject() {
                    log::warn!("Video encoder MFT shutdown failed: {error}");
                }
            }
        }
    }
}

pub struct EncodedH264 {
    pub avcc_header: Option<Vec<u8>>,
    pub avcc_nalus: Vec<u8>,
    pub keyframe: bool,
    pub pts_ms: u64,
}

unsafe fn configure_video_mft(
    mft: &IMFTransform,
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    bps: u32,
    keyframe_sec: u32,
    mf_profile: Option<u32>,
    rate_control: EncoderRateControl,
    real_time: bool,
    quality: Option<f32>,
) -> Result<(Option<IMFMediaEventGenerator>, bool)> {
    // SAFETY: Caller passes a freshly activated video encoder `IMFTransform`.
    unsafe {
        let mut event_gen = None;
        if let Ok(attrs) = mft.GetAttributes()
            && attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0
        {
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            event_gen = Some(mft.cast::<IMFMediaEventGenerator>()?);
        }

        let gop = (fps * keyframe_sec.clamp(1, 10)).max(fps);
        let max_bps = bps.saturating_mul(3) / 2;
        let rc_mode = match rate_control {
            EncoderRateControl::Cbr => RATE_CONTROL_CBR,
            EncoderRateControl::Vbr => RATE_CONTROL_PEAK_CONSTRAINED_VBR,
            EncoderRateControl::Quality => RATE_CONTROL_QUALITY,
        };
        let quality_val = quality.map(|q| (q.clamp(0.1, 1.0) * 100.0).round() as u32);
        let apply_codec_api = |mft: &IMFTransform| {
            if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE, &VARIANT::from(rc_mode));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MEAN_BIT_RATE, &VARIANT::from(bps));
                if rate_control == EncoderRateControl::Vbr {
                    let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MAX_BIT_RATE, &VARIANT::from(max_bps));
                }
                if let Some(q) = quality_val
                    && rate_control == EncoderRateControl::Quality
                {
                    let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_QUALITY, &VARIANT::from(q));
                }
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_GOP_SIZE, &VARIANT::from(gop));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_LOW_LATENCY, &VARIANT::from(real_time));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT, &VARIANT::from(0u32));
            }
        };
        apply_codec_api(mft);

        let mark_sdr = |mt: &windows::Win32::Media::MediaFoundation::IMFMediaType| -> Result<()> {
            use windows::Win32::Media::MediaFoundation::*;
            mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            Ok(())
        };
        let subtype = codec.mf_subtype();
        let make_out_type = |profile: Option<u32>| -> Result<windows::Win32::Media::MediaFoundation::IMFMediaType> {
            let mt = MFCreateMediaType()?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            mark_sdr(&mt)?;
            mt.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
            mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
            mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
            if let Some(p) = profile {
                mt.SetUINT32(&MF_MT_MPEG2_PROFILE, p)?;
            }
            Ok(mt)
        };
        let out_type = make_out_type(mf_profile)?;
        if mft.SetOutputType(0, &out_type, 0).is_err() {
            // Retry without explicit profile if a hardware MFT prefers auto profile selection.
            let fallback_out = make_out_type(None)?;
            mft.SetOutputType(0, &fallback_out, 0)?;
        }

        let in_type = MFCreateMediaType()?;
        in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        mark_sdr(&in_type)?;
        in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
        in_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
        in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
        mft.SetInputType(0, &in_type, 0)?;

        // Re-apply CodecAPI after types are negotiated (required by some hardware MFTs).
        apply_codec_api(mft);

        let provides_samples = mft
            .GetOutputStreamInfo(0)
            .map(|info| {
                let mask = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
                (info.dwFlags & mask) != 0
            })
            .unwrap_or(false);

        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok((event_gen, provides_samples))
    }
}

unsafe fn try_open_hardware_encoder(
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    bps: u32,
    keyframe_sec: u32,
    mf_profile: Option<u32>,
    rate_control: EncoderRateControl,
    real_time: bool,
    quality: Option<f32>,
) -> Option<(IMFTransform, Option<IMFMediaEventGenerator>, IMFActivate, bool, String, Option<GpuConverter>)> {
    // SAFETY: Enumerates and activates Media Foundation hardware video encoder MFTs.
    unsafe {
        let out_reg = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: codec.mf_subtype(),
        };
        let mut raw_acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        if MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&out_reg),
            &mut raw_acts,
            &mut count,
        )
        .is_err()
            || raw_acts.is_null()
            || count == 0
        {
            return None;
        }

        let mut activates = Vec::with_capacity(count as usize);
        let slice = std::slice::from_raw_parts_mut(raw_acts, count as usize);
        for slot in slice.iter_mut() {
            if let Some(act) = slot.take() {
                activates.push(act);
            }
        }
        CoTaskMemFree(Some(raw_acts.cast()));

        // Prefer NVIDIA NVENC / AMD AMF / Intel Quick Sync hardware encoders.
        activates.sort_by_key(|act| {
            let name = act
                .cast::<IMFAttributes>()
                .ok()
                .and_then(|a| attr_string(&a, &MFT_FRIENDLY_NAME_Attribute))
                .unwrap_or_default();
            encoder_vendor_rank(&name)
        });

        for act in activates {
            let name = act
                .cast::<IMFAttributes>()
                .ok()
                .and_then(|a| attr_string(&a, &MFT_FRIENDLY_NAME_Attribute))
                .unwrap_or_else(|| format!("Hardware {codec:?} MFT"));
            let Ok(mft) = act.ActivateObject::<IMFTransform>() else {
                continue;
            };
            let gpu = if d3d_device::gpu_acceleration_enabled() {
                if let Ok(attrs) = mft.GetAttributes() {
                    let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                }
                match GpuConverter::open(&mft, &act, width, height, fps) {
                    Ok(gpu) => Some(gpu),
                    Err(e) => {
                        log::warn!("D3D11 input unavailable on {name}: {e:#}");
                        None
                    }
                }
            } else { None };
            match configure_video_mft(
                &mft,
                codec,
                width,
                height,
                fps,
                bps,
                keyframe_sec,
                mf_profile,
                rate_control,
                real_time,
                quality,
            ) {
                Ok((event_gen, provides_samples)) => {
                    return Some((mft, event_gen, act, provides_samples, name, gpu));
                }
                Err(e) => {
                    log::warn!("Hardware {codec:?} MFT '{name}' unavailable ({e}); trying next encoder");
                    let _ = act.ShutdownObject();
                }
            }
        }
        None
    }
}

impl H264Encoder {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_sec: u32,
        profile: u8,
        prefer_hardware: bool,
    ) -> Result<Self> {
        Self::new_configured(
            VideoCodec::H264,
            width,
            height,
            fps,
            bitrate_kbps,
            keyframe_sec,
            profile,
            prefer_hardware,
            EncoderRateControl::Cbr,
            true,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_configured(
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_sec: u32,
        profile: u8,
        prefer_hardware: bool,
        rate_control: EncoderRateControl,
        real_time: bool,
        quality: Option<f32>,
    ) -> Result<Self> {
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        if codec == VideoCodec::Av1 {
            bail!("AV1 encoding is not yet wired to the FLV/MP4 muxer");
        }
        let width = (width & !1).max(64);
        let height = (height & !1).max(64);
        let fps = fps.clamp(1, 120);
        let bps = bitrate_kbps.clamp(300, 120_000) * 1000;
        let mf_profile = match codec {
            VideoCodec::H264 => Some(match profile {
                0 => eAVEncH264VProfile_Base.0 as u32,
                1 => eAVEncH264VProfile_Main.0 as u32,
                _ => eAVEncH264VProfile_High.0 as u32,
            }),
            // HEVC Main profile = 1; hardware MFTs also auto-select on fallback.
            VideoCodec::Hevc => Some(1),
            VideoCodec::Av1 => None,
        };

        // SAFETY: Standard Media Foundation video encoder MFT creation & stream type setup.
        let (mft, event_gen, activation, provides_samples, name, gpu) = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if prefer_hardware
                && let Some((mft, event_gen, activation, provides_samples, name, gpu)) =
                    try_open_hardware_encoder(
                        codec,
                        width,
                        height,
                        fps,
                        bps,
                        keyframe_sec,
                        mf_profile,
                        rate_control,
                        real_time,
                        quality,
                    )
            {
                log::info!(
                    "{codec:?} encoder active: {name} (hardware=true, rc={rate_control:?}, async={}, provides_samples={provides_samples}, dxgi_gpu={})",
                    event_gen.is_some(),
                    gpu.is_some(),
                );
                (mft, event_gen, Some(activation), provides_samples, name, gpu)
            } else if codec == VideoCodec::Hevc {
                bail!("No hardware HEVC encoder MFT available on this system");
            } else {
                let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;
                let (event_gen, provides_samples) = configure_video_mft(
                    &mft,
                    VideoCodec::H264,
                    width,
                    height,
                    fps,
                    bps,
                    keyframe_sec,
                    mf_profile,
                    rate_control,
                    real_time,
                    quality,
                )?;
                let name = "Microsoft H.264 Software MFT".to_string();
                log::info!("H.264 encoder active: {name} (hardware=false, rc={rate_control:?})");
                (mft, event_gen, None, provides_samples, name, None)
            }
        };

        Ok(Self {
            mft,
            event_gen,
            activation,
            provides_samples,
            pending_inputs: 0,
            finished: false,
            codec,
            name,
            width,
            height,
            fps,
            gpu,
            nv12_buf: Vec::new(),
            last_frame: None,
            avcc: None,
            vps: None,
            sps: None,
            pps: None,
        })
    }

    pub fn is_hardware(&self) -> bool {
        self.activation.is_some()
    }

    pub fn is_hevc(&self) -> bool {
        self.codec == VideoCodec::Hevc
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_bitrate_kbps(&mut self, kbps: u32) -> bool {
        let bps = kbps.clamp(300, 50_000) * 1000;
        // SAFETY: Best-effort dynamic bitrate adjustment via ICodecAPI.
        unsafe {
            if let Ok(codec_api) = self.mft.cast::<ICodecAPI>() {
                return codec_api
                    .SetValue(&CODECAPI_AVENC_COMMON_MEAN_BIT_RATE, &VARIANT::from(bps))
                    .is_ok();
            }
        }
        false
    }

    /// Finish once while the packet sink is still alive.
    pub fn finish(&mut self) -> Vec<EncodedH264> {
        let mut packets = Vec::new();
        if !self.finished {
            self.finished = true;
            // SAFETY: exclusive access to the transform before its final shutdown.
            unsafe {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                if !self.drain_for_shutdown(&mut packets) {
                    log::warn!("H.264 drain incomplete, flushing remaining samples");
                    let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
                }
            }
        }
        packets
    }

    fn drain_for_shutdown(&mut self, packets: &mut Vec<EncodedH264>) -> bool {
        // Bound shutdown if a device is removed or the driver stops responding.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        // SAFETY: Exclusive access during Drop, after end-of-stream and before ShutdownObject.
        unsafe {
            if self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).is_err() {
                return false;
            }
            let Some(events) = self.event_gen.clone() else {
                while std::time::Instant::now() < deadline {
                    match self.drain_one_output(0, packets) {
                        Ok(true) => continue,
                        Ok(false) => return true,
                        Err(_) => return false,
                    }
                }
                return false;
            };
            while std::time::Instant::now() < deadline {
                match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(event) => {
                        let kind = event.GetType().unwrap_or(0);
                        if kind == METransformDrainComplete.0 as u32 {
                            return true;
                        }
                        if kind == METransformHaveOutput.0 as u32 {
                            if self.drain_one_output(0, packets).is_err() {
                                return false;
                            }
                        }
                    }
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err(_) => return false,
                }
            }
        }
        false
    }

    unsafe fn drain_one_output(&mut self, fallback_pts_ms: u64, results: &mut Vec<EncodedH264>) -> Result<bool> {
        // SAFETY: Calls `IMFTransform::ProcessOutput` once and parses Annex-B H.264 NALUs.
        unsafe {
            let prealloc = if self.provides_samples {
                None
            } else {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let alloc_bytes = info.cbSize.max(self.width * self.height);
                let out_mem = MFCreateMemoryBuffer(alloc_bytes)?;
                let out_sample = MFCreateSample()?;
                out_sample.AddBuffer(&out_mem)?;
                Some(out_sample)
            };

            let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(prealloc),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let res = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
            let taken_sample = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
            let _taken_events = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);

            if let Err(err) = res {
                if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    return Ok(false);
                }
                if err.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    if let Ok(new_type) = self.mft.GetOutputAvailableType(0, 0) {
                        let _ = self.mft.SetOutputType(0, &new_type, 0);
                    }
                    return Ok(true);
                }
                return Err(err.into());
            }

            if let Some(s) = taken_sample {
                let out_pts_ms = s.GetSampleTime().map(|t| (t.max(0) / 10_000) as u64).unwrap_or(fallback_pts_ms);
                if let Ok(b) = s.ConvertToContiguousBuffer() {
                    let mut ptr = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    b.Lock(&mut ptr, None, Some(&mut cur_len))?;
                    if !ptr.is_null() && cur_len > 0 {
                        let annex_b = std::slice::from_raw_parts(ptr, cur_len as usize);
                        if let Some(pkt) = self.parse_annex_b(annex_b, out_pts_ms) {
                            results.push(pkt);
                        }
                    }
                    let _ = b.Unlock();
                }
            }
            Ok(true)
        }
    }

    fn input_buffer(&mut self, frame: &PixelBuffer) -> Result<windows::Win32::Media::MediaFoundation::IMFMediaBuffer> {
        if let Some(gpu) = &mut self.gpu {
            match gpu.convert(frame) {
                Ok(buf) => return Ok(buf),
                Err(error) => {
                    log::warn!("Falling back to CPU conversion: {error:#}");
                    self.gpu = None;
                    self.last_frame = None;
                }
            }
        }
        let unchanged = !self.nv12_buf.is_empty() && self.last_frame.as_ref().is_some_and(|prev| prev.ptr_eq(frame));
        if !unchanged {
            frame.write_nv12_into(self.width as usize, self.height as usize, &mut self.nv12_buf);
            self.last_frame = Some(frame.clone());
        }
        // SAFETY: buffer length matches the complete packed NV12 allocation.
        unsafe {
            let buf = MFCreateMemoryBuffer(self.nv12_buf.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(self.nv12_buf.as_ptr(), ptr, self.nv12_buf.len());
            buf.Unlock()?;
            buf.SetCurrentLength(self.nv12_buf.len() as u32)?;

            Ok(buf)
        }
    }

    fn submit_input(&mut self, sample: &windows::Win32::Media::MediaFoundation::IMFSample, frame: &PixelBuffer) -> Result<()> {
        // SAFETY: reuse the time-stamped sample only if the MFT rejected it.
        unsafe {
            if let Err(error) = self.mft.ProcessInput(0, sample, 0) {
                if self.gpu.take().is_none() {
                    return Err(error.into());
                }
                log::warn!("DXGI sample rejected, retrying with CPU conversion: {error}");
                sample.RemoveAllBuffers()?;
                let buffer = self.input_buffer(frame)?;
                sample.AddBuffer(&buffer)?;
                self.mft.ProcessInput(0, sample, 0)?;
            }
        }
        Ok(())
    }

    pub fn encode(&mut self, frame: &PixelBuffer, pts_ms: u64, duration_ms: u64, force_keyframe: bool) -> Result<Vec<EncodedH264>> {
        anyhow::ensure!(!self.finished, "encoder already finished");
        let buf = self.input_buffer(frame)?;
        let pts_100ns = (pts_ms as i64) * 10_000;
        let dur_100ns = (duration_ms.max(1) as i64) * 10_000;

        // SAFETY: Submits NV12 sample to H.264 MFT (async hardware or sync) and drains encoded output.
        unsafe {
            let mut results = Vec::new();
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(pts_100ns)?;
            sample.SetSampleDuration(dur_100ns)?;

            if let Some(evgen) = self.event_gen.clone() {
                // Drain non-blocking events first so pending_inputs stays fresh.
                loop {
                    match evgen.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                        Ok(ev) => {
                            let kind = ev.GetType().unwrap_or(0);
                            if kind == METransformNeedInput.0 as u32 {
                                self.pending_inputs += 1;
                            } else if kind == METransformHaveOutput.0 as u32 {
                                let _ = self.drain_one_output(pts_ms, &mut results)?;
                            }
                        }
                        Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                        Err(e) => return Err(e.into()),
                    }
                }

                // Wait for the hardware MFT to request our input frame (draining outputs along the way).
                let mut spins = 0u32;
                while self.pending_inputs == 0 && spins < 64 {
                    spins += 1;
                    let ev = evgen.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
                    let kind = ev.GetType().unwrap_or(0);
                    if kind == METransformNeedInput.0 as u32 {
                        self.pending_inputs += 1;
                    } else if kind == METransformHaveOutput.0 as u32 {
                        let _ = self.drain_one_output(pts_ms, &mut results)?;
                    }
                }

                if self.pending_inputs > 0 {
                    self.pending_inputs -= 1;
                    if force_keyframe
                        && let Ok(codec_api) = self.mft.cast::<ICodecAPI>()
                    {
                        let _ = codec_api.SetValue(&CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME, &VARIANT::from(1u32));
                    }
                    self.submit_input(&sample, frame)?;
                }

                // Drain any immediately completed outputs without blocking.
                loop {
                    match evgen.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                        Ok(ev) => {
                            let kind = ev.GetType().unwrap_or(0);
                            if kind == METransformNeedInput.0 as u32 {
                                self.pending_inputs += 1;
                            } else if kind == METransformHaveOutput.0 as u32 {
                                let _ = self.drain_one_output(pts_ms, &mut results)?;
                            }
                        }
                        Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                        Err(e) => return Err(e.into()),
                    }
                }
            } else {
                if force_keyframe
                    && let Ok(codec_api) = self.mft.cast::<ICodecAPI>()
                {
                    let _ = codec_api.SetValue(&CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME, &VARIANT::from(1u32));
                }
                self.submit_input(&sample, frame)?;
                while self.drain_one_output(pts_ms, &mut results)? {}
            }

            Ok(results)
        }
    }

    fn parse_annex_b(&mut self, data: &[u8], pts_ms: u64) -> Option<EncodedH264> {
        let mut nalus = Vec::new();
        let mut i = 0usize;
        while i < data.len() {
            let start = find_start_code(data, i)?;
            let nalu_start = start.0 + start.1;
            let next = find_start_code(data, nalu_start).map(|(p, _)| p).unwrap_or(data.len());
            if next > nalu_start {
                nalus.push(&data[nalu_start..next]);
            }
            i = next;
        }
        if nalus.is_empty() {
            return None;
        }
        let mut keyframe = false;
        let mut avcc_header = None;
        let mut avcc_nalus = Vec::with_capacity(data.len() + 16);
        let mut got_new_params = false;

        if self.codec == VideoCodec::Hevc {
            for nalu in nalus {
                if nalu.len() < 2 {
                    continue;
                }
                let nalu_type = (nalu[0] >> 1) & 0x3F;
                match nalu_type {
                    32 => {
                        if self.vps.as_deref() != Some(nalu) {
                            self.vps = Some(nalu.to_vec());
                            got_new_params = true;
                        }
                    }
                    33 => {
                        if self.sps.as_deref() != Some(nalu) {
                            self.sps = Some(nalu.to_vec());
                            got_new_params = true;
                        }
                    }
                    34 => {
                        if self.pps.as_deref() != Some(nalu) {
                            self.pps = Some(nalu.to_vec());
                            got_new_params = true;
                        }
                    }
                    // IRAP pictures: BLA (16..=18), IDR (19..=20), CRA (21)
                    16..=21 => {
                        keyframe = true;
                        avcc_nalus.extend_from_slice(&(nalu.len() as u32).to_be_bytes());
                        avcc_nalus.extend_from_slice(nalu);
                    }
                    // VCL non-IRAP slices (0..=15) and SEI (39..=40)
                    0..=15 | 39 | 40 => {
                        avcc_nalus.extend_from_slice(&(nalu.len() as u32).to_be_bytes());
                        avcc_nalus.extend_from_slice(nalu);
                    }
                    _ => {}
                }
            }
            if got_new_params
                && let (Some(vps), Some(sps), Some(pps)) = (&self.vps, &self.sps, &self.pps)
                && let Some(record) = build_hvcc_record(vps, sps, pps)
            {
                self.avcc = Some(record.clone());
                avcc_header = Some(record);
            }
        } else {
            for nalu in nalus {
                let nalu_type = nalu[0] & 0x1F;
                match nalu_type {
                    7 => {
                        if self.sps.as_deref() != Some(nalu) {
                            self.sps = Some(nalu.to_vec());
                            got_new_params = true;
                        }
                    }
                    8 => {
                        if self.pps.as_deref() != Some(nalu) {
                            self.pps = Some(nalu.to_vec());
                            got_new_params = true;
                        }
                    }
                    5 => {
                        keyframe = true;
                        avcc_nalus.extend_from_slice(&(nalu.len() as u32).to_be_bytes());
                        avcc_nalus.extend_from_slice(nalu);
                    }
                    1 | 2 | 3 | 4 | 6 => {
                        avcc_nalus.extend_from_slice(&(nalu.len() as u32).to_be_bytes());
                        avcc_nalus.extend_from_slice(nalu);
                    }
                    _ => {}
                }
            }

            if got_new_params
                && let (Some(sps), Some(pps)) = (&self.sps, &self.pps)
                && sps.len() >= 4
            {
                let record = build_avcc_record(sps, pps);
                self.avcc = Some(record.clone());
                avcc_header = Some(record);
            }
        }

        if avcc_nalus.is_empty() {
            return None;
        }
        Some(EncodedH264 { avcc_header, avcc_nalus, keyframe, pts_ms })
    }

    pub fn flush(&mut self) {
        // SAFETY: Standard MFT flush message.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }
}

fn find_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                return Some((i, 3));
            }
            if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                return Some((i, 4));
            }
        }
        i += 1;
    }
    None
}

/// Builds a standard ISO/IEC 14496-15 AVCDecoderConfigurationRecord (`avcC`) from SPS and PPS.
fn build_avcc_record(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(11 + sps.len() + pps.len());
    out.push(1); // configurationVersion
    out.push(sps[1]); // AVCProfileIndication
    out.push(sps[2]); // profile_compatibility
    out.push(sps[3]); // AVCLevelIndication
    out.push(0xFF); // lengthSizeMinusOne = 3 (4-byte NALU length prefix)
    out.push(0xE1); // numOfSequenceParameterSets = 1
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1); // numOfPictureParameterSets = 1
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    out
}

/// Removes H.264/HEVC emulation prevention bytes (`0x00 0x00 0x03` -> `0x00 0x00`) to yield RBSP.
fn strip_emulation_prevention(payload: &[u8]) -> Vec<u8> {
    let mut rbsp = Vec::with_capacity(payload.len());
    let mut zeros = 0u32;
    for &b in payload {
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        rbsp.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    rbsp
}

/// Builds a standard ISO/IEC 14496-15 HEVCDecoderConfigurationRecord (`hvcC`) from VPS, SPS, and PPS.
fn build_hvcc_record(vps: &[u8], sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 15 {
        return None;
    }
    // Strip the 2-byte HEVC NALU header, then remove emulation-prevention bytes to parse SPS RBSP.
    let rbsp = strip_emulation_prevention(&sps[2..]);
    // rbsp[0]: sps_video_parameter_set_id(4) | sps_max_sub_layers_minus1(3) | sps_temporal_id_nesting_flag(1)
    // rbsp[1..13]: general_profile_tier_level (12 bytes, byte-aligned).
    if rbsp.len() < 13 {
        return None;
    }
    let max_sub_layers_minus1 = (rbsp[0] >> 1) & 0x07;
    let temporal_id_nesting = rbsp[0] & 0x01;
    let num_temporal_layers = (max_sub_layers_minus1 + 1).min(7);

    let mut out = Vec::with_capacity(38 + vps.len() + sps.len() + pps.len());
    out.push(1); // configurationVersion
    out.extend_from_slice(&rbsp[1..13]); // profile_space/tier/profile_idc, compat flags (4), constraint flags (6), level_idc
    out.extend_from_slice(&[0xF0, 0x00]); // reserved(4) + min_spatial_segmentation_idc(12)
    out.push(0xFC); // reserved(6) + parallelismType(2)
    out.push(0xFD); // reserved(6) + chromaFormat(2) = 1 (4:2:0)
    out.push(0xF8); // reserved(5) + bitDepthLumaMinus8(3) = 0 (8-bit)
    out.push(0xF8); // reserved(5) + bitDepthChromaMinus8(3) = 0 (8-bit)
    out.extend_from_slice(&[0x00, 0x00]); // avgFrameRate = 0 (unspecified)
    // constantFrameRate(2)=0 | numTemporalLayers(3) | temporalIdNested(1) | lengthSizeMinusOne(2)=3
    out.push((num_temporal_layers << 3) | (temporal_id_nesting << 2) | 0x03);
    out.push(3); // numOfArrays: VPS, SPS, PPS

    for (nal_type, nalu) in [(32u8, vps), (33u8, sps), (34u8, pps)] {
        out.push(0x80 | nal_type); // array_completeness=1 | reserved=0 | NAL_unit_type
        out.extend_from_slice(&1u16.to_be_bytes()); // numNalus = 1
        out.extend_from_slice(&(nalu.len() as u16).to_be_bytes());
        out.extend_from_slice(nalu);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires PHOENIX_LIVE_D3D11=1 and a DXGI-aware H.264 MFT"]
    fn gpu_surface_colors_and_encoding() -> Result<()> {
        use windows::Win32::Media::MediaFoundation::IMF2DBuffer;
        let mut enc = H264Encoder::new(640, 360, 30, 2500, 2, 2, true)?;
        anyhow::ensure!(enc.gpu.is_some(), "GPU converter not available");
        let layers = PixelBuffer::opaque_layers(vec![
            (PixelBuffer::solid(640, 360, 0xff0000).unwrap(), 0, 0),
            (PixelBuffer::solid(64, 64, 0x00ff00).unwrap(), 32, 16),
        ]).unwrap();
        let plane: IMF2DBuffer = enc.input_buffer(&layers)?.cast()?;
        let mut pixels = vec![0; 640 * 360 * 3 / 2];
        // SAFETY: destination covers both planes.
        unsafe { plane.ContiguousCopyTo(&mut pixels)? };
        let reference = layers.to_nv12(640, 360);
        for i in [0, 640 * 32 + 48, 640 * 32 + 96, 640 * 80 + 48] {
            assert!(pixels[i].abs_diff(reference[i]) <= 3);
        }
        let mut packets = 0;
        for n in 0..45 {
            let color = [0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0][n % 5];
            let frame = PixelBuffer::solid(640, 360, color).unwrap();
            if n < 5 {
                let buffer = enc.input_buffer(&frame)?;
                let plane: IMF2DBuffer = buffer.cast()?;
                let mut out = vec![0; 640 * 360 * 3 / 2];
                // SAFETY: the vector holds the complete packed 640x360 NV12 surface.
                unsafe { plane.ContiguousCopyTo(&mut out)? };
                let expected = frame.to_nv12(640, 360);
                for i in [0, 640 * 360, 640 * 360 + 1] {
                    assert!(out[i].abs_diff(expected[i]) <= 3, "{color:x} at {i}: {} vs {}", out[i], expected[i]);
                }
            }
            packets += enc.encode(&frame, n as u64 * 33, 33, n == 0)?.len();
        }
        packets += enc.finish().len();
        assert!(enc.finish().is_empty());
        anyhow::ensure!(enc.gpu.is_some() && packets == 45, "only {packets} GPU packets");
        Ok(())
    }

    #[test]
    #[ignore = "requires PHOENIX_TEST_MEDIA with a video and audio stream"]
    fn media_contains_video_and_audio() -> Result<()> {
        let path = std::env::var("PHOENIX_TEST_MEDIA")?;
        let mut reader = VideoFileReader::open(Path::new(&path))?;
        let (mut frames, mut audio) = (0, 0);
        for _ in 0..200 {
            match reader.next_sample()? {
                Some(DecodedMedia::Video { .. }) => frames += 1,
                Some(DecodedMedia::Audio { .. }) => audio += 1,
                Some(DecodedMedia::Eof) => break,
                _ => {}
            }
        }
        anyhow::ensure!(frames > 0 && audio > 0, "{frames} frames, {audio} audio packets");
        Ok(())
    }

    #[test]
    #[ignore = "requires a red MJPEG AVI in PHOENIX_TEST_RED"]
    fn hd_mjpeg_uses_jpeg_matrix_when_untagged() -> Result<()> {
        let path = std::env::var("PHOENIX_TEST_RED")?;
        let mut reader = VideoFileReader::open(Path::new(&path))?;
        for _ in 0..30 {
            if let Some(DecodedMedia::Video { frame, .. }) = reader.next_sample()? {
                let i = frame.stride() * (frame.height() / 2) + frame.width() / 2 * 4;
                let px = &frame.bgra()[i..i + 4];
                assert!(px[0] < 6 && px[1] < 6 && px[2] > 248, "decoded red {px:?}");
                return Ok(());
            }
        }
        anyhow::bail!("no MJPEG video frame")
    }

    #[test]
    fn gpu_compositor_to_nvenc_zero_copy_pipeline() -> Result<()> {
        use super::super::d3d_compositor::{D3dCompositor, GpuLayer, GpuLayerFilters, GpuLayerSource};
        let studio = D3dStudioDevice::shared()?;
        let mut comp = D3dCompositor::new(studio)?;
        let mut enc = H264Encoder::new(640, 360, 30, 2500, 2, 2, true)?;
        if enc.gpu.is_none() {
            // Skip cleanly on software-only CI runners without DXGI-aware hardware H.264 MFT.
            return Ok(());
        }
        let mut overlay_px = vec![0u8; 64 * 64 * 4];
        for px in overlay_px.chunks_exact_mut(4) {
            px.copy_from_slice(&[255, 128, 0, 180]);
        }
        let overlay = PixelBuffer::new_bgra(64, 64, overlay_px).unwrap();
        let mut packets = 0usize;
        for n in 0..30 {
            let color = [0x1020A0, 0x20A040, 0xA02020][n % 3];
            let layers = [
                GpuLayer {
                    source: GpuLayerSource::Color(color),
                    x: 0.0,
                    y: 0.0,
                    w: 640.0,
                    h: 360.0,
                    opacity: 1.0,
                    region: [0.0, 0.0, 1.0, 1.0],
                    rotation_deg: 0.0,
                    flip_h: false,
                    flip_v: false,
                    shape: None,
                    filters: GpuLayerFilters::default(),
                },
                GpuLayer {
                    source: GpuLayerSource::Frame(&overlay),
                    x: 24.0,
                    y: 24.0,
                    w: 64.0,
                    h: 64.0,
                    opacity: 1.0,
                    region: [0.0, 0.0, 1.0, 1.0],
                    rotation_deg: 0.0,
                    flip_h: false,
                    flip_v: false,
                    shape: None,
                    filters: GpuLayerFilters::default(),
                },
            ];
            let (prog, prev) = comp.render_program(&layers, (640, 360), (640, 360), Some((320, 180)))?;
            anyhow::ensure!(prog.is_gpu(), "program frame should remain GPU-resident");
            anyhow::ensure!(prev.is_some(), "preview frame should be produced");
            packets += enc.encode(&prog, n as u64 * 33, 33, n == 0)?.len();
        }
        packets += enc.finish().len();
        anyhow::ensure!(enc.gpu.is_some(), "encoder fell back to CPU during zero-copy GPU run");
        anyhow::ensure!(packets == 30, "expected 30 encoded packets, got {packets}");
        Ok(())
    }

    #[test]
    fn hardware_encoder_discovery_and_hevc_encoding() -> Result<()> {
        let h264 = list_hardware_encoders(VideoCodec::H264);
        let hevc = list_hardware_encoders(VideoCodec::Hevc);
        let av1 = list_hardware_encoders(VideoCodec::Av1);
        println!("MF HW encoders: H.264={h264:?} HEVC={hevc:?} AV1={av1:?}");

        if !has_hardware_hevc() {
            // Software-only CI runner without HEVC hardware MFT: skip cleanly.
            return Ok(());
        }
        let mut enc = H264Encoder::new_configured(
            VideoCodec::Hevc,
            640,
            360,
            30,
            4000,
            2,
            2,
            true,
            EncoderRateControl::Vbr,
            false,
            Some(0.84),
        )?;
        anyhow::ensure!(enc.is_hardware(), "HEVC encoder must run on hardware");
        anyhow::ensure!(enc.is_hevc(), "HEVC encoder must report is_hevc=true");

        let mut got_hvcc = false;
        let mut got_keyframe = false;
        let mut packets = 0usize;
        for n in 0..30 {
            let color = [0x1122aa, 0x22aa44, 0xaa2222][n % 3];
            let frame = PixelBuffer::solid(640, 360, color).unwrap();
            for pkt in enc.encode(&frame, n as u64 * 33, 33, n == 0)? {
                if let Some(hvcc) = &pkt.avcc_header {
                    anyhow::ensure!(hvcc.len() >= 23 && hvcc[0] == 1, "invalid hvcC record len={}", hvcc.len());
                    got_hvcc = true;
                }
                got_keyframe |= pkt.keyframe;
                packets += 1;
            }
        }
        for pkt in enc.finish() {
            if let Some(hvcc) = &pkt.avcc_header {
                anyhow::ensure!(hvcc.len() >= 23 && hvcc[0] == 1);
                got_hvcc = true;
            }
            got_keyframe |= pkt.keyframe;
            packets += 1;
        }
        anyhow::ensure!(got_hvcc, "HEVC encoder did not emit hvcC sequence header");
        anyhow::ensure!(got_keyframe, "HEVC encoder did not emit an IRAP keyframe");
        anyhow::ensure!(packets == 30, "expected 30 HEVC packets, got {packets}");
        Ok(())
    }
}
