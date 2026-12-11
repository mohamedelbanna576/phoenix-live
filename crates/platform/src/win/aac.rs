//! AAC-LC encoder on Windows using Windows Media Foundation (`CLSID_AACMFTEncoder`).
//! Matches the exact public API of macOS `platform::aac::AacEncoder`.

use std::sync::OnceLock;
use windows::Win32::Media::MediaFoundation::{
    AACMFTEncoder, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Audio, MFSTARTUP_NOSOCKET, MFStartup, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_OUTPUT_DATA_BUFFER,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

static MF_INIT: OnceLock<bool> = OnceLock::new();

pub(crate) fn ensure_mf() -> bool {
    *MF_INIT.get_or_init(|| {
        // SAFETY: One-time Media Foundation initialization for the process.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_ok()
        }
    })
}

/// Encodes interleaved f32 PCM blocks into raw AAC-LC frames (payload type 0).
pub struct AacEncoder {
    mft: IMFTransform,
    sample_rate: u32,
    output_rate: u32,
    channels: u32,
    frames_per_packet: u32,
    out: Vec<u8>,
    pcm_queue: Vec<i16>,
    resample_phase: f64,
    pts_100ns: i64,
}

// SAFETY: `AacEncoder` is only accessed through `&mut self` (never shared across threads concurrently).
unsafe impl Send for AacEncoder {}

impl AacEncoder {
    pub fn new(
        sample_rate: u32,
        output_rate: u32,
        channels: u32,
        frames_per_packet: u32,
        bitrate_bps: u32,
    ) -> Result<Self, i32> {
        if !(8_000..=384_000).contains(&sample_rate)
            || !(8_000..=96_000).contains(&output_rate)
            || !(1..=2).contains(&channels)
            || !(1..=4096).contains(&frames_per_packet)
        {
            return Err(-50);
        }
        if !ensure_mf() {
            return Err(-1);
        }
        // MF AAC encoder supports standard bitrates (96, 128, 160, 192 kbps).
        let mf_bitrate = match bitrate_bps {
            0..=112_000 => 96_000u32,
            112_001..=144_000 => 128_000u32,
            144_001..=176_000 => 160_000u32,
            _ => 192_000u32,
        };
        let target_rate = if output_rate == 44_100 { 44_100 } else { 48_000 };

        // SAFETY: Standard Media Foundation COM creation & configuration of AAC MFT.
        let mft: IMFTransform = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.code().0)?;

            let out_type = MFCreateMediaType().map_err(|e| e.code().0)?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(|e| e.code().0)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).map_err(|e| e.code().0)?;
            out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(|e| e.code().0)?;
            out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, target_rate).map_err(|e| e.code().0)?;
            out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).map_err(|e| e.code().0)?;
            out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, mf_bitrate / 8).map_err(|e| e.code().0)?;
            out_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(|e| e.code().0)?; // raw AAC frames
            out_type.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29).map_err(|e| e.code().0)?;
            mft.SetOutputType(0, &out_type, 0).map_err(|e| e.code().0)?;

            let in_type = MFCreateMediaType().map_err(|e| e.code().0)?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(|e| e.code().0)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(|e| e.code().0)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(|e| e.code().0)?;
            in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, target_rate).map_err(|e| e.code().0)?;
            in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).map_err(|e| e.code().0)?;
            mft.SetInputType(0, &in_type, 0).map_err(|e| e.code().0)?;

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|e| e.code().0)?;
            mft
        };

        Ok(Self {
            mft,
            sample_rate,
            output_rate: target_rate,
            channels,
            frames_per_packet,
            out: Vec::with_capacity(8192),
            pcm_queue: Vec::with_capacity(frames_per_packet as usize * channels as usize * 2),
            resample_phase: 0.0,
            pts_100ns: 0,
        })
    }

    pub fn leading_frames(&self) -> u32 {
        1024
    }

    pub fn encode(&mut self, pcm: &[f32]) -> Result<Option<&[u8]>, i32> {
        let ch = self.channels as usize;
        let expected = (self.frames_per_packet as usize) * ch;
        if pcm.len() != expected {
            return Err(-50);
        }

        // Convert f32 -> i16 (with lightweight linear resample if sample_rate != output_rate).
        if self.sample_rate == self.output_rate {
            for &s in pcm {
                self.pcm_queue.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
        } else {
            let ratio = self.sample_rate as f64 / self.output_rate as f64;
            let in_frames = self.frames_per_packet as usize;
            let mut pos = self.resample_phase;
            while (pos as usize) < in_frames {
                let i0 = pos as usize;
                let i1 = (i0 + 1).min(in_frames - 1);
                let frac = (pos - i0 as f64) as f32;
                for c in 0..ch {
                    let s = pcm[i0 * ch + c] * (1.0 - frac) + pcm[i1 * ch + c] * frac;
                    self.pcm_queue.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
                }
                pos += ratio;
            }
            self.resample_phase = pos - in_frames as f64;
        }

        let need_samples = (self.frames_per_packet as usize) * ch;
        if self.pcm_queue.len() >= need_samples {
            let chunk: Vec<i16> = self.pcm_queue.drain(..need_samples).collect();
            self.feed_pcm(&chunk)?;
        }

        self.pull_output()
    }

    fn feed_pcm(&mut self, pcm: &[i16]) -> Result<(), i32> {
        let byte_len = pcm.len() * 2;
        let duration_100ns = (self.frames_per_packet as i64 * 10_000_000) / self.output_rate as i64;
        // SAFETY: Copies PCM bytes into an MF memory buffer and submits the sample to the MFT.
        unsafe {
            let buf = MFCreateMemoryBuffer(byte_len as u32).map_err(|e| e.code().0)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None).map_err(|e| e.code().0)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr().cast::<u8>(), ptr, byte_len);
            buf.Unlock().map_err(|e| e.code().0)?;
            buf.SetCurrentLength(byte_len as u32).map_err(|e| e.code().0)?;

            let sample = MFCreateSample().map_err(|e| e.code().0)?;
            sample.AddBuffer(&buf).map_err(|e| e.code().0)?;
            sample.SetSampleTime(self.pts_100ns).map_err(|e| e.code().0)?;
            sample.SetSampleDuration(duration_100ns).map_err(|e| e.code().0)?;
            self.pts_100ns += duration_100ns;
            self.mft.ProcessInput(0, &sample, 0).map_err(|e| e.code().0)?;
        }
        Ok(())
    }

    fn pull_output(&mut self) -> Result<Option<&[u8]>, i32> {
        self.out.clear();
        // SAFETY: Allocates an MF output sample matching GetOutputStreamInfo and pulls encoded AAC data.
        unsafe {
            let info = self.mft.GetOutputStreamInfo(0).map_err(|e| e.code().0)?;
            let buf = MFCreateMemoryBuffer(info.cbSize.max(8192)).map_err(|e| e.code().0)?;
            let sample = MFCreateSample().map_err(|e| e.code().0)?;
            sample.AddBuffer(&buf).map_err(|e| e.code().0)?;

            let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(sample)),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let res = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
            let taken_sample = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
            let _taken_events = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);

            if let Err(err) = res {
                if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    return Ok(None);
                }
                return Err(err.code().0);
            }
            if let Some(s) = taken_sample
                && let Ok(b) = s.ConvertToContiguousBuffer()
            {
                let mut ptr = std::ptr::null_mut();
                let mut cur_len = 0u32;
                b.Lock(&mut ptr, None, Some(&mut cur_len)).map_err(|e| e.code().0)?;
                if cur_len > 0 && !ptr.is_null() {
                    let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                    self.out.extend_from_slice(slice);
                }
                let _ = b.Unlock();
            }
        }
        Ok((!self.out.is_empty()).then_some(self.out.as_slice()))
    }

    pub fn reset(&mut self) {
        self.pcm_queue.clear();
        self.resample_phase = 0.0;
        // SAFETY: Standard MFT flush message.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }
}
