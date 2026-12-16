//! Windows H.264 video encoder powered by Windows Media Foundation (`CLSID_MSH264EncoderMFT`).
//! Implements the exact public API expected by `engine::core` and `engine::flv`.

use super::flv::{self, MediaPacket};
use super::sys::PixelBuffer;
use crate::config::{EncoderKind, H264Profile, RateControl};
use anyhow::Result;
use parking_lot::Mutex;
use platform::media_win::{EncoderRateControl, H264Encoder, VideoCodec};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct VideoEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub keyframe_sec: u32,
    pub kind: EncoderKind,
    pub profile: H264Profile,
    pub rate_control: RateControl,
    pub real_time: bool,
    pub quality: Option<f32>,
}

pub type PacketSink = Box<dyn Fn(MediaPacket) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeNeed {
    Now,
    Recovery,
}

pub type KeyframeRequester = Arc<dyn Fn(Option<u8>, KeyframeNeed) + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct FrameTick {
    pub index: u64,
    pub fps: u32,
    pub align: u64,
}

const RECOVERY_MAX_WAIT_SEC: u64 = 3;
const NO_GOP: u64 = u64::MAX;

pub struct KeyframeClock(Mutex<ClockState>);

struct ClockState {
    now: bool,
    recovery: bool,
    last_gop: u64,
    last_key_tick: u64,
    decided: Option<(u64, bool)>,
}

impl KeyframeClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(ClockState {
            now: true,
            recovery: false,
            last_gop: NO_GOP,
            last_key_tick: NO_GOP,
            decided: None,
        })))
    }

    fn request(&self, need: KeyframeNeed) {
        let mut state = self.0.lock();
        match need {
            KeyframeNeed::Now => state.now = true,
            KeyframeNeed::Recovery => state.recovery = true,
        }
    }

    fn decide(&self, tick: FrameTick, keyframe_sec: u32) -> bool {
        let mut state = self.0.lock();
        if let Some((index, keyframe)) = state.decided
            && index == tick.index
        {
            return keyframe;
        }
        if !tick.index.is_multiple_of(tick.align.max(1)) {
            return false;
        }
        let fps = u64::from(tick.fps.max(1));
        let gop_ticks = (fps * u64::from(keyframe_sec.clamp(1, 10))).max(1);
        let gop = tick.index / gop_ticks;
        let scheduled = std::mem::replace(&mut state.last_gop, gop) != gop;
        let until_next = gop_ticks - (tick.index % gop_ticks);
        let recovery_now = state.recovery && until_next > fps * RECOVERY_MAX_WAIT_SEC;
        let keyframe = scheduled || state.now || recovery_now;
        if keyframe {
            state.now = false;
            state.recovery = false;
            state.last_key_tick = tick.index;
        }
        state.decided = Some((tick.index, keyframe));
        keyframe
    }
}

pub struct VideoEncoder {
    inner: Mutex<H264Encoder>,
    hardware: bool,
    hevc: bool,
    name: String,
    sink: PacketSink,
    cfg: VideoEncoderConfig,
    track: u8,
    keyframes: Arc<KeyframeClock>,
    bitrate_kbps: AtomicU32,
    encoded: AtomicU64,
    failed: AtomicU64,
}

impl VideoEncoder {
    pub fn new(cfg: &VideoEncoderConfig, sink: PacketSink) -> Result<Self> {
        Self::new_in_group(cfg, 0, (cfg.width, cfg.height), sink, KeyframeClock::new())
    }

    #[allow(dead_code)]
    pub fn new_track(cfg: &VideoEncoderConfig, track: u8, input_size: (u32, u32), sink: PacketSink) -> Result<Self> {
        Self::new_in_group(cfg, track, input_size, sink, KeyframeClock::new())
    }

    pub fn new_in_group(
        cfg: &VideoEncoderConfig,
        track: u8,
        _input_size: (u32, u32),
        sink: PacketSink,
        keyframes: Arc<KeyframeClock>,
    ) -> Result<Self> {
        let profile_code = match cfg.profile {
            H264Profile::Baseline => 0,
            H264Profile::Main => 1,
            H264Profile::High => 2,
        };
        let codec = if cfg.kind.is_hevc() { VideoCodec::Hevc } else { VideoCodec::H264 };
        let prefer_hardware = !matches!(cfg.kind, EncoderKind::H264Software);
        let rate_control = if cfg.quality.is_some() {
            EncoderRateControl::Quality
        } else {
            match cfg.rate_control {
                RateControl::Cbr => EncoderRateControl::Cbr,
                RateControl::Abr => EncoderRateControl::Vbr,
            }
        };
        let enc = H264Encoder::new_configured(
            codec,
            cfg.width,
            cfg.height,
            cfg.fps,
            cfg.bitrate_kbps,
            cfg.keyframe_sec,
            profile_code,
            prefer_hardware,
            rate_control,
            cfg.real_time,
            cfg.quality,
        )?;
        let hardware = enc.is_hardware();
        let hevc = enc.is_hevc();
        let name = enc.name().to_string();
        Ok(Self {
            inner: Mutex::new(enc),
            hardware,
            hevc,
            name,
            sink,
            cfg: cfg.clone(),
            track,
            keyframes,
            bitrate_kbps: AtomicU32::new(cfg.bitrate_kbps),
            encoded: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        })
    }

    pub fn hardware(&self) -> Option<bool> {
        Some(self.hardware)
    }

    pub fn name(&self) -> Option<String> {
        Some(self.name.clone())
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps.load(Ordering::Relaxed)
    }

    pub fn set_bitrate(&self, kbps: u32) -> bool {
        let ok = self.inner.lock().set_bitrate_kbps(kbps);
        if ok {
            self.bitrate_kbps.store(kbps, Ordering::Relaxed);
        }
        ok
    }

    pub fn request(&self, need: KeyframeNeed) {
        self.keyframes.request(need);
    }

    #[allow(dead_code)]
    pub fn encode(&self, frame: &PixelBuffer, pts_ms: u64, duration_ms: u64) -> bool {
        let idx = self.encoded.load(Ordering::Relaxed);
        let tick = FrameTick { index: idx, fps: self.cfg.fps, align: 1 };
        self.encode_at(frame, pts_ms, duration_ms, tick)
    }

    pub fn encode_at(&self, frame: &PixelBuffer, pts_ms: u64, duration_ms: u64, tick: FrameTick) -> bool {
        let force_key = self.keyframes.decide(tick, self.cfg.keyframe_sec);
        let encoded = {
            let mut enc = self.inner.lock();
            enc.encode(frame, pts_ms, duration_ms, force_key)
        };
        match encoded {
            Ok(packets) => {
                self.deliver(packets);
                true
            }
            Err(err) => {
                let count = self.failed.fetch_add(1, Ordering::Relaxed) + 1;
                if count.is_power_of_two() {
                    log::warn!("H.264 encode error ({count}): {err}");
                }
                false
            }
        }
    }

    fn deliver(&self, packets: Vec<platform::media_win::EncodedH264>) {
        for pkt in packets {
            if let Some(avcc) = &pkt.avcc_header {
                (self.sink)(flv::video_sequence_header_track(avcc, self.hevc, self.track));
            }
            if let Some(mp) = flv::video_frame_track(
                pkt.avcc_nalus.len(),
                pkt.keyframe,
                pkt.pts_ms as u32,
                0,
                self.hevc,
                self.track,
                |dst| {
                    dst.extend_from_slice(&pkt.avcc_nalus);
                    true
                },
            ) {
                (self.sink)(mp);
                self.encoded.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn frames_encoded(&self) -> u64 {
        self.encoded.load(Ordering::Relaxed)
    }

    pub fn frames_failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        let pending = self.inner.get_mut().finish();
        if !std::thread::panicking() {
            self.deliver(pending);
        }
    }
}
