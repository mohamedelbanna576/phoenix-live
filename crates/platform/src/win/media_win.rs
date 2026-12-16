//! Windows Media Foundation camera capture, video file decoding, and H.264 video encoding.

use super::aac::ensure_mf;
use super::video_gpu::GpuConverter;
use super::cv::PixelBuffer;
use anyhow::{Result, bail};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264EncoderMFT, ICodecAPI, IMFActivate, IMFAttributes, IMFMediaEventGenerator, IMFMediaSource,
    IMFSourceReader, IMFTransform, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformHaveOutput,
    METransformDrainComplete, METransformNeedInput, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSourceReaderFromMediaSource, MFCreateSourceReaderFromURL,
    MFEnumDeviceSources, MFMediaType_Audio, MFMediaType_Video, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive, eAVEncH264VProfile_Base, eAVEncH264VProfile_High, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{GUID, Interface, PCWSTR};

// CodecAPI GUIDs for H.264 encoder tuning (keyframe interval, bitrate, force keyframe, zero B-frames).
const CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE: GUID = GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);
const CODECAPI_AVENC_COMMON_MEAN_BIT_RATE: GUID = GUID::from_u128(0xf7222374_2144_4815_b550_a37f8e12ee52);
const CODECAPI_AVENC_MPV_GOP_SIZE: GUID = GUID::from_u128(0x95f31b26_95a4_41aa_9303_246a7fc6eef1);
const CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME: GUID = GUID::from_u128(0x398c1b98_8353_475a_9ef2_8f265d260345);
const CODECAPI_AVENC_COMMON_LOW_LATENCY: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
const CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT: GUID = GUID::from_u128(0x8d390aac_dc5c_4200_b57f_814d04babab2);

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

/// Reads live RGB32 (BGRA) frames from a Windows camera via `IMFSourceReader`.
pub struct CameraReader {
    reader: IMFSourceReader,
    width: usize,
    height: usize,
    stride: isize,
}

impl CameraReader {
    pub fn open(device_id: &str) -> Result<Self> {
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        // SAFETY: Enumerates cameras, activates matching device, and creates an RGB32 SourceReader.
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

            let out_type = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &out_type)?;

            let actual = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
            let packed = actual.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = ((packed >> 32) as u32).max(2) as usize;
            let height = ((packed & 0xFFFF_FFFF) as u32).max(2) as usize;
            let stride = (width * 4) as isize;
            Ok(Self { reader, width, height, stride })
        }
    }

    pub fn read_frame(&mut self) -> Result<Option<PixelBuffer>> {
        // SAFETY: Reads next video sample from the SourceReader and copies top-down BGRA pixels.
        unsafe {
            let mut flags = 0u32;
            let mut sample = None;
            self.reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )?;
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(None);
            }
            let Some(sample) = sample else { return Ok(None) };
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            buf.Lock(&mut ptr, None, Some(&mut cur_len))?;
            let frame = if !ptr.is_null() && cur_len as usize >= self.width * self.height * 4 {
                let len = self.width * self.height * 4;
                let mut pixels = vec![0u8; len];
                let src = std::slice::from_raw_parts(ptr, len);
                if self.stride > 0 {
                    pixels.copy_from_slice(src);
                } else {
                    let row_bytes = self.width * 4;
                    for y in 0..self.height {
                        let sy = self.height - 1 - y;
                        pixels[y * row_bytes..(y + 1) * row_bytes]
                            .copy_from_slice(&src[sy * row_bytes..(sy + 1) * row_bytes]);
                    }
                }
                for px in pixels.chunks_exact_mut(4) {
                    px[3] = 255;
                }
                PixelBuffer::new_bgra(self.width, self.height, pixels)
            } else {
                None
            };
            let _ = buf.Unlock();
            Ok(frame)
        }
    }
}

/// Decodes video + audio files (MP4/MOV/MKV/WMV) via Windows Media Foundation.
pub struct VideoFileReader {
    reader: IMFSourceReader,
    pub width: usize,
    pub height: usize,
    pub has_audio: bool,
    pub audio_channels: u32,
    pub audio_rate: u32,
    video_stream: u32,
    audio_stream: Option<u32>,
}

pub enum DecodedMedia {
    Video { pts_secs: f64, frame: PixelBuffer },
    Audio { pts_secs: f64, samples: Vec<f32>, channels: u32, rate: u32 },
    Eof,
}

impl VideoFileReader {
    pub fn open(path: &Path) -> Result<Self> {
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: Opens a Media Foundation SourceReader from a null-terminated UTF-16 file path.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1)?;
            if let Some(a) = &attrs {
                let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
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
            vtype.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(video_stream, None, &vtype)?;
            let actual_v = reader.GetCurrentMediaType(video_stream)?;
            let packed = actual_v.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = ((packed >> 32) as u32).max(2) as usize;
            let height = ((packed & 0xFFFF_FFFF) as u32).max(2) as usize;

            let mut has_audio = false;
            let mut audio_channels = 2u32;
            let mut audio_rate = 48_000u32;
            if let Some(index) = audio && let Ok(atype) = MFCreateMediaType() {
                let _ = atype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
                let _ = atype.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
                if reader
                    .SetCurrentMediaType(index, None, &atype)
                    .is_ok()
                {
                    if let Ok(actual_a) = reader.GetCurrentMediaType(index) {
                        reader.SetStreamSelection(index, true)?;
                        has_audio = true;
                        audio_channels = actual_a.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1);
                        audio_rate = actual_a.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000).max(8000);
                    }
                }
            }

            Ok(Self {
                reader,
                width,
                height,
                has_audio,
                audio_channels,
                audio_rate,
                video_stream,
                audio_stream: audio.filter(|_| has_audio),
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
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(Some(DecodedMedia::Eof));
            }
            let Some(sample) = sample else { return Ok(None) };
            let pts_secs = (timestamp.max(0) as f64) / 10_000_000.0;
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            buf.Lock(&mut ptr, None, Some(&mut cur_len))?;

            let mut out = None;
            if !ptr.is_null() && cur_len > 0 {
                let is_video = stream_ix == self.video_stream;
                if is_video && cur_len as usize >= self.width * self.height * 4 {
                    let len = self.width * self.height * 4;
                    let mut pixels = vec![0u8; len];
                    std::ptr::copy_nonoverlapping(ptr, pixels.as_mut_ptr(), len);
                    for px in pixels.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    if let Some(frame) = PixelBuffer::new_bgra_opaque(self.width, self.height, pixels) {
                        out = Some(DecodedMedia::Video { pts_secs, frame });
                    }
                } else if self.has_audio && Some(stream_ix) == self.audio_stream {
                    let count = (cur_len as usize) / 4;
                    let slice = std::slice::from_raw_parts(ptr.cast::<f32>(), count);
                    out = Some(DecodedMedia::Audio {
                        pts_secs,
                        samples: slice.to_vec(),
                        channels: self.audio_channels,
                        rate: self.audio_rate,
                    });
                }
            }
            let _ = buf.Unlock();
            Ok(out)
        }
    }
}

/// Real H.264 encoder powered by Windows Media Foundation.
/// Prefers GPU hardware MFTs (NVIDIA NVENC, Intel Quick Sync, AMD AMF via `MFTEnumEx`)
/// and falls back cleanly to Microsoft's software MFT (`CLSID_MSH264EncoderMFT`).
/// Accepts NV12 frames and outputs AVCC-formatted NALUs + `avcC` decoder config record.
pub struct H264Encoder {
    // Keep the activation alive until its asynchronous worker has been shut down.
    activation: Option<IMFActivate>,
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    provides_samples: bool,
    pending_inputs: usize,
    finished: bool,
    width: u32,
    height: u32,
    fps: u32,
    gpu: Option<GpuConverter>,
    nv12_buf: Vec<u8>,
    last_frame: Option<PixelBuffer>,
    avcc: Option<Vec<u8>>,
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
                    log::warn!("H.264 MFT shutdown failed: {error}");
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

unsafe fn configure_h264_mft(
    mft: &IMFTransform,
    width: u32,
    height: u32,
    fps: u32,
    bps: u32,
    keyframe_sec: u32,
    mf_profile: u32,
) -> Result<(Option<IMFMediaEventGenerator>, bool)> {
    // SAFETY: Caller passes a freshly activated H.264 encoder `IMFTransform`.
    unsafe {
        let mut event_gen = None;
        if let Ok(attrs) = mft.GetAttributes()
            && attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0
        {
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            event_gen = Some(mft.cast::<IMFMediaEventGenerator>()?);
        }

        // Pre-configure low-latency CBR & zero B-frames where the MFT accepts CodecAPI before media types.
        let gop = (fps * keyframe_sec.clamp(1, 10)).max(fps);
        let apply_codec_api = |mft: &IMFTransform| {
            if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE, &VARIANT::from(0u32)); // CBR
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MEAN_BIT_RATE, &VARIANT::from(bps));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_GOP_SIZE, &VARIANT::from(gop));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_LOW_LATENCY, &VARIANT::from(true));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT, &VARIANT::from(0u32));
            }
        };
        apply_codec_api(mft);

        let out_type = MFCreateMediaType()?;
        out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out_type.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
        out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
        out_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
        out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
        out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, mf_profile)?;
        if mft.SetOutputType(0, &out_type, 0).is_err() {
            // Retry without explicit profile if a hardware MFT prefers auto profile selection.
            let fallback_out = MFCreateMediaType()?;
            fallback_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            fallback_out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            fallback_out.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            fallback_out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            fallback_out.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
            fallback_out.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
            fallback_out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
            mft.SetOutputType(0, &fallback_out, 0)?;
        }

        let in_type = MFCreateMediaType()?;
        in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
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

unsafe fn try_open_hardware_h264(
    width: u32,
    height: u32,
    fps: u32,
    bps: u32,
    keyframe_sec: u32,
    mf_profile: u32,
) -> Option<(IMFTransform, Option<IMFMediaEventGenerator>, IMFActivate, bool, String, Option<GpuConverter>)> {
    // SAFETY: Enumerates and activates Media Foundation hardware H.264 encoder MFTs.
    unsafe {
        let out_reg = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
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
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.contains("nvidia") || name.contains("nvenc") {
                0
            } else if name.contains("amd") || name.contains("amf") {
                1
            } else if name.contains("intel") || name.contains("quick sync") {
                2
            } else {
                3
            }
        });

        for act in activates {
            let name = act
                .cast::<IMFAttributes>()
                .ok()
                .and_then(|a| attr_string(&a, &MFT_FRIENDLY_NAME_Attribute))
                .unwrap_or_else(|| "Hardware H.264 MFT".to_string());
            let Ok(mft) = act.ActivateObject::<IMFTransform>() else {
                continue;
            };
            let gpu = if std::env::var("PHOENIX_LIVE_D3D11").as_deref() == Ok("1") {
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
            match configure_h264_mft(&mft, width, height, fps, bps, keyframe_sec, mf_profile) {
                Ok((event_gen, provides_samples)) => {
                    return Some((mft, event_gen, act, provides_samples, name, gpu));
                }
                Err(e) => {
                    log::warn!("Hardware H.264 MFT '{name}' unavailable ({e}); trying next encoder");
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
        if !ensure_mf() {
            bail!("Media Foundation unavailable");
        }
        let width = (width & !1).max(64);
        let height = (height & !1).max(64);
        let fps = fps.clamp(1, 120);
        let bps = bitrate_kbps.clamp(300, 50_000) * 1000;
        let mf_profile = match profile {
            0 => eAVEncH264VProfile_Base.0 as u32,
            1 => eAVEncH264VProfile_Main.0 as u32,
            _ => eAVEncH264VProfile_High.0 as u32,
        };

        // SAFETY: Standard Media Foundation H.264 encoder MFT creation & stream type setup.
        let (mft, event_gen, activation, provides_samples, gpu) = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if prefer_hardware
                && let Some((mft, event_gen, activation, provides_samples, name, gpu)) =
                    try_open_hardware_h264(width, height, fps, bps, keyframe_sec, mf_profile)
            {
                log::info!(
                    "H.264 encoder active: {name} (hardware=true, async={}, provides_samples={provides_samples})",
                    event_gen.is_some()
                );
                (mft, event_gen, Some(activation), provides_samples, gpu)
            } else {
                let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;
                let (event_gen, provides_samples) =
                    configure_h264_mft(&mft, width, height, fps, bps, keyframe_sec, mf_profile)?;
                log::info!("H.264 encoder active: Microsoft Software H.264 MFT (hardware=false)");
                (mft, event_gen, None, provides_samples, None)
            }
        };

        Ok(Self {
            mft,
            event_gen,
            activation,
            provides_samples,
            pending_inputs: 0,
            finished: false,
            width,
            height,
            fps,
            gpu,
            nv12_buf: Vec::new(),
            last_frame: None,
            avcc: None,
            sps: None,
            pps: None,
        })
    }

    pub fn is_hardware(&self) -> bool {
        self.activation.is_some()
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
}
