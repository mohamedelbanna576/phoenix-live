//! Windows camera background segmentation fallback (forwards raw camera frames safely).

use super::capture::{FrameSlot, MaskedSlot};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub struct Segmenter {
    pub output: Arc<MaskedSlot>,
    pub fast: bool,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Segmenter {
    pub fn start(input: Arc<FrameSlot>, fast: bool, active: Arc<AtomicBool>) -> Self {
        let output = Arc::new(MaskedSlot::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (out, flag) = (output.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("phoenix-live-segment".into())
            .spawn(move || {
                let mut generation = 0u64;
                while !flag.load(Ordering::Relaxed) {
                    let Some((frame, next)) = input.wait_newer(generation, Duration::from_millis(25)) else {
                        continue;
                    };
                    generation = next;
                    if !active.load(Ordering::Relaxed) {
                        continue;
                    }
                    let mask = frame.clone();
                    out.publish(frame, mask);
                }
            })
            .ok();
        Self { output, fast, stop, thread }
    }
}

impl Drop for Segmenter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}
