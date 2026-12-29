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
    thread: Option<std::thread::JoinHandle<()>>,
}

impl VideoPlayer {
    pub fn start(
        path: &str,
        slot: Arc<FrameSlot>,
        control: Arc<VideoControl>,
        active: Arc<AtomicBool>,
        fps: u32,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (path, stop, ctl) = (path.to_string(), cancelled.clone(), control.clone());
        let thread = std::thread::Builder::new()
            .name("phoenix-live-video".into())
            .spawn(move || {
                platform::process::set_thread_qos(platform::process::ThreadQos::UserInitiated);
                play(&path, &slot, &ctl, &stop, &active, fps);
            })
            .ok();
        Self { cancelled, control, thread }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.control.audio.clear();
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

fn sleep_cancel(dur: Duration, cancelled: &AtomicBool) {
    let mut left = dur;
    while !left.is_zero() && !cancelled.load(Ordering::Relaxed) {
        let step = left.min(Duration::from_millis(25));
        std::thread::sleep(step);
        left = left.saturating_sub(step);
    }
}

// Position publication between compositor deadlines. Starting a 60 Hz file
// exactly on a 60 Hz render boundary can alternate between stale and skipped
// pictures even when both clocks are individually accurate.
fn playback_origin(now: Instant, fps: u32) -> Instant {
    let (_, tick, next) = super::sys::video_ticks(now, fps.max(1));
    tick + (next - tick) / 2
}

fn play(
    path: &str,
    slot: &FrameSlot,
    control: &VideoControl,
    cancelled: &AtomicBool,
    active: &AtomicBool,
    fps: u32,
) {
    if path.is_empty() {
        return;
    }
    while !cancelled.load(Ordering::Relaxed) {
        if !Path::new(path).is_file() {
            sleep_cancel(Duration::from_millis(500), cancelled);
            continue;
        }
        let Ok(mut reader) = VideoFileReader::open(Path::new(path)) else {
            sleep_cancel(Duration::from_secs(2), cancelled);
            continue;
        };
        let mut start = playback_origin(Instant::now(), fps);
        let mut produced = false;
        while !cancelled.load(Ordering::Relaxed) {
            // The engine keeps consuming while streaming or recording, even when
            // minimized. Suspend the decoder only when there is no consumer.
            if !active.load(Ordering::Acquire) {
                let paused = Instant::now();
                while !active.load(Ordering::Acquire) && !cancelled.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(25));
                }
                start += paused.elapsed();
                continue;
            }
            match reader.next_sample() {
                Ok(Some(DecodedMedia::Video { pts_secs, frame })) => {
                    produced = true;
                    // Keep the media timeline aligned with the compositor after resume.
                    let target = start + Duration::from_secs_f64(pts_secs.max(0.0));
                    let wait = target.saturating_duration_since(Instant::now());
                    if !wait.is_zero() {
                        sleep_cancel(wait.min(Duration::from_secs(1)), cancelled);
                    }
                    if active.load(Ordering::Relaxed) && !cancelled.load(Ordering::Relaxed) {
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
                std::thread::sleep(Duration::from_millis(25));
            }
            if !produced {
                sleep_cancel(Duration::from_secs(1), cancelled);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn file_playback_stays_between_compositor_ticks() {
    for fps in [24, 30, 50, 60] {
        let now = Instant::now();
        let origin = playback_origin(now, fps);
        for frame in [0, 1, 59, 123, 60 * 7200] {
            let at = origin + Duration::from_secs_f64(frame as f64 / fps as f64);
            let (_, tick, next) = super::sys::video_ticks(at, fps);
            let margin = Duration::from_secs_f64(0.45 / fps as f64);
            assert!(at - tick >= margin && next - at >= margin);
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires PHOENIX_TEST_MEDIA with motion and audio"]
fn inactive_video_suspends_and_resumes_both_tracks() {
    let path = std::env::var("PHOENIX_TEST_MEDIA").unwrap();
    let slot = Arc::new(FrameSlot::default());
    let control = Arc::new(VideoControl::default());
    let active = Arc::new(AtomicBool::new(true));
    let player = VideoPlayer::start(&path, slot.clone(), control.clone(), active.clone(), 60);
    let wait_for_av = |previous| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while slot.generation() < previous + 5 || !control.audio.is_live() {
            assert!(Instant::now() < deadline, "video or audio failed to start");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_for_av(0);
    active.store(false, Ordering::Release);
    std::thread::sleep(Duration::from_millis(150));
    let paused = slot.generation();
    std::thread::sleep(Duration::from_millis(650));
    assert_eq!(paused, slot.generation());
    assert!(!control.audio.is_live());
    active.store(true, Ordering::Release);
    wait_for_av(paused);
    active.store(false, Ordering::Release);
    drop(player);
}
