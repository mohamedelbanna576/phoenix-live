//! Windows browser source placeholder (renders a crisp info overlay when added).

use super::capture::FrameSlot;
use crate::config::BrowserSource;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub struct BrowserCapture;

impl BrowserCapture {
    pub fn start(source: &BrowserSource, slot: Arc<FrameSlot>, _active: Arc<AtomicBool>) -> Self {
        let label = if source.url.is_empty() {
            "Browser source".to_string()
        } else {
            format!("Browser: {}", source.url)
        };
        if let Some(frame) = platform::cg::render_text_bgra(&label, "Segoe UI", 28.0, false, 0xE6E8EE, Some(source.width.max(320))) {
            slot.publish(frame);
        }
        Self
    }
}
