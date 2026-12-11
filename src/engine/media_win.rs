//! Windows video file playback source using Windows Media Foundation `IMFSourceReader`.

use super::audio::{AudioInput, SAMPLE_RATE};
use super::capture::FrameSlot;
use platform::media_win::{DecodedMedia, VideoFileReader};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct VideoControl {
    pub audio: Arc<AudioInput>,
    pub looping: AtomicBool,
}

impl Default for VideoControl {
    fn default() -> Self {
        Self { audio: Arc::new(AudioInput::default()), looping: AtomicBool::new(true) }
    }
}

pub struct VideoPlayer {
    cancelled: Arc<AtomicBool>,
    control: Arc<VideoControl>,
}

impl VideoPlayer {
    pub fn start(
        path: &str,
        slot: Arc<FrameSlot>,
        control: Arc<VideoControl>,
        active: Arc<AtomicBool>,
        _fps: u32,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (path, stop, ctl) = (path.to_string(), cancelled.clone(), control.clone());
        let _ = std::thread::Builder::new().name("phoenix-live-video".into()).spawn(move || {
            platform::process::set_thread_qos(platform::process::ThreadQos::UserInitiated);
            play(&path, &slot, &ctl, &stop, &active);
        });
        Self { cancelled, control }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.control.audio.clear();
    }
}

fn play(path: &str, slot: &FrameSlot, control: &VideoControl, cancelled: &AtomicBool, active: &AtomicBool) {
    if path.is_empty() {
        return;
    }
    while !cancelled.load(Ordering::Relaxed) {
        if !Path::new(path).is_file() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let Ok(mut reader) = VideoFileReader::open(Path::new(path)) else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let start = Instant::now();
        let mut produced = false;
        while !cancelled.load(Ordering::Relaxed) {
            match reader.next_sample() {
                Ok(Some(DecodedMedia::Video { pts_secs, frame })) => {
                    produced = true;
                    if active.load(Ordering::Relaxed) {
                        let target = start + Duration::from_secs_f64(pts_secs.max(0.0));
                        let now = Instant::now();
                        if target > now {
                            let wait = (target - now).min(Duration::from_secs(1));
                            std::thread::sleep(wait);
                        }
                        slot.publish(frame);
                    }
                }
                Ok(Some(DecodedMedia::Audio { samples, channels, rate, .. })) => {
                    produced = true;
                    let ch = channels.max(1) as usize;
                    let frames = samples.len() / ch;
                    if frames > 0 {
                        if rate == SAMPLE_RATE {
                            control.audio.push_interleaved(&samples, ch, None);
                        } else {
                            control.audio.push_resampled(frames, rate, None, |i| {
                                let l = samples[i * ch];
                                let r = if ch >= 2 { samples[i * ch + 1] } else { l };
                                [l, r]
                            });
                        }
                    }
                }
                Ok(Some(DecodedMedia::Eof)) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => {
                    log::warn!("Video playback error ({path}): {e}");
                    break;
                }
            }
        }
        if !produced || !control.looping.load(Ordering::Relaxed) {
            while !cancelled.load(Ordering::Relaxed) && !control.looping.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            if !produced {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}
