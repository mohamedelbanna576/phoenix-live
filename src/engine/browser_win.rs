//! Web capture is unavailable on Windows. Never draw a browser URL (it may
//! include a private overlay token) into the preview, recording or stream.

use super::capture::FrameSlot;
use crate::config::BrowserSource;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub struct BrowserCapture;

impl BrowserCapture {
    pub fn start(_source: &BrowserSource, _slot: Arc<FrameSlot>, _active: Arc<AtomicBool>) -> Self {
        Self
    }
}

#[cfg(test)]
#[test]
fn browser_placeholder_never_publishes_private_urls() {
    let source = BrowserSource { url: "https://example.com/overlay?token=private".into(), ..BrowserSource::default() };
    let slot = Arc::<FrameSlot>::default();
    let _capture = BrowserCapture::start(&source, slot.clone(), Arc::new(AtomicBool::new(true)));
    assert!(slot.get().is_none());
}
