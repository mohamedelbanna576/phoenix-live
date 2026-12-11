//! Windows Media Foundation camera capture, video file decoding, and H.264 video encoding.

use super::aac::ensure_mf;
use super::cv::PixelBuffer;
use anyhow::{Result, bail};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264EncoderMFT, ICodecAPI, IMFActivate, IMFAttributes, IMFMediaSource, IMFSourceReader, IMFTransform,
    MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READERF_ENDOFSTREAM,
    MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSourceReaderFromMediaSource, MFCreateSourceReaderFromURL, MFEnumDeviceSources,
    MFMediaType_Audio, MFMediaType_Video, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_OUTPUT_DATA_BUFFER, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive, eAVEncH264VProfile_Base, eAVEncH264VProfile_High, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{GUID, Interface, PCWSTR};

// CodecAPI GUIDs for H.264 encoder tuning (keyframe interval, bitrate, force keyframe).
const CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE: GUID = GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);
const CODECAPI_AVENC_COMMON_MEAN_BIT_RATE: GUID = GUID::from_u128(0xf7222374_2144_4815_b550_a37f8e12ee52);
const CODECAPI_AVENC_MPV_GOP_SIZE: GUID = GUID::from_u128(0x95f31b26_95a4_41aa_9303_246a7fc6eef1);
const CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME: GUID = GUID::from_u128(0x398c1b98_8353_475a_9ef2_8f265d260345);
const CODECAPI_AVENC_COMMON_LOW_LATENCY: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);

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
    audio_stream: u32,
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

            let vtype = MFCreateMediaType()?;
            vtype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            vtype.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &vtype)?;
            let actual_v = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
            let packed = actual_v.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = ((packed >> 32) as u32).max(2) as usize;
            let height = ((packed & 0xFFFF_FFFF) as u32).max(2) as usize;

            let mut has_audio = false;
            let mut audio_channels = 2u32;
            let mut audio_rate = 48_000u32;
            if let Ok(atype) = MFCreateMediaType() {
                let _ = atype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
                let _ = atype.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
                if reader
                    .SetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, None, &atype)
                    .is_ok()
                {
                    if let Ok(actual_a) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32) {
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
                video_stream: MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                audio_stream: MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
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
                let is_video = stream_ix == 0 || stream_ix == self.video_stream;
                if is_video && cur_len as usize >= self.width * self.height * 4 {
                    let len = self.width * self.height * 4;
                    let mut pixels = vec![0u8; len];
                    std::ptr::copy_nonoverlapping(ptr, pixels.as_mut_ptr(), len);
                    for px in pixels.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    if let Some(frame) = PixelBuffer::new_bgra(self.width, self.height, pixels) {
                        out = Some(DecodedMedia::Video { pts_secs, frame });
                    }
                } else if self.has_audio && (stream_ix == 1 || stream_ix == self.audio_stream) {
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

/// Real H.264 encoder powered by Windows Media Foundation (`CLSID_CMSH264EncoderMFT`).
/// Accepts NV12 frames and outputs AVCC-formatted NALUs + `avcC` decoder config record.
pub struct H264Encoder {
    mft: IMFTransform,
    width: u32,
    height: u32,
    fps: u32,
    avcc: Option<Vec<u8>>,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

// SAFETY: Access to `H264Encoder` is serialized by mutex/ownership in `video_encoder.rs`.
unsafe impl Send for H264Encoder {}

pub struct EncodedH264 {
    pub avcc_header: Option<Vec<u8>>,
    pub avcc_nalus: Vec<u8>,
    pub keyframe: bool,
    pub pts_ms: u64,
}

impl H264Encoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate_kbps: u32, keyframe_sec: u32, profile: u8) -> Result<Self> {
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
        let mft: IMFTransform = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;

            let out_type = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
            out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, mf_profile)?;
            mft.SetOutputType(0, &out_type, 0)?;

            let in_type = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
            in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
            mft.SetInputType(0, &in_type, 0)?;

            // Configure GOP size, low latency, and CBR via ICodecAPI when supported.
            if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
                let gop = (fps * keyframe_sec.clamp(1, 10)).max(fps);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE, &VARIANT::from(0u32)); // CBR
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MEAN_BIT_RATE, &VARIANT::from(bps));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_GOP_SIZE, &VARIANT::from(gop));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_LOW_LATENCY, &VARIANT::from(true));
            }

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft
        };

        Ok(Self { mft, width, height, fps, avcc: None, sps: None, pps: None })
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

    pub fn encode(&mut self, frame: &PixelBuffer, pts_ms: u64, duration_ms: u64, force_keyframe: bool) -> Result<Vec<EncodedH264>> {
        let nv12 = frame.to_nv12(self.width as usize, self.height as usize);
        let pts_100ns = (pts_ms as i64) * 10_000;
        let dur_100ns = (duration_ms.max(1) as i64) * 10_000;

        // SAFETY: Submits NV12 sample to H.264 MFT and drains all available encoded output samples.
        unsafe {
            if force_keyframe
                && let Ok(codec_api) = self.mft.cast::<ICodecAPI>()
            {
                let _ = codec_api.SetValue(&CODECAPI_AVENC_VIDEO_FORCE_KEY_FRAME, &VARIANT::from(1u32));
            }
            let buf = MFCreateMemoryBuffer(nv12.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, nv12.len());
            buf.Unlock()?;
            buf.SetCurrentLength(nv12.len() as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(pts_100ns)?;
            sample.SetSampleDuration(dur_100ns)?;
            self.mft.ProcessInput(0, &sample, 0)?;

            let mut results = Vec::new();
            loop {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let alloc_bytes = info.cbSize.max(self.width * self.height);
                let out_mem = MFCreateMemoryBuffer(alloc_bytes)?;
                let out_sample = MFCreateSample()?;
                out_sample.AddBuffer(&out_mem)?;

                let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(out_sample)),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let res = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
                let taken_sample = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                let _taken_events = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);

                if let Err(err) = res {
                    if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                        break;
                    }
                    if err.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                        if let Ok(new_type) = self.mft.GetOutputAvailableType(0, 0) {
                            let _ = self.mft.SetOutputType(0, &new_type, 0);
                        }
                        continue;
                    }
                    return Err(err.into());
                }

                if let Some(s) = taken_sample {
                    let out_pts_ms = s.GetSampleTime().map(|t| (t.max(0) / 10_000) as u64).unwrap_or(pts_ms);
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
